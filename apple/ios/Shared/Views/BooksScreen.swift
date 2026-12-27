import SwiftUI
import WebKit

/// One open entry: the SPA in a web view, under a native bar whose title,
/// back button and hamburger menu follow what the page reports
/// (`NativeBridge`). Shared by both apps.
struct BooksScreen: View {
    let route: Route
    @Environment(AppModel.self) private var model
    @Environment(BooksStore.self) private var store
    @State private var session: BooksSession?
    @State private var error: String?
    /// The error is about access: offer "Allow Access…".
    @State private var errorWantsAccess = false
    /// `openFile` refused a journal with includes: the folder is needed.
    @State private var needsFolder: String?
    /// The journal includes files outside its folder: locate each.
    @State private var needsLocate: NeedsLocate?
    /// Files the journal needs are still downloading.
    @State private var downloading = false
    @State private var pickedFolder: PickedFolder?
    /// The owner cancelled (or failed) the unlock prompt for this ledger.
    @State private var lockedOut = false
    @State private var awake = ScreenAwake()
    /// The hamburger is open: the bar it hangs from stays.
    @State private var menuOpen = false
    @Environment(\.scenePhase) private var scenePhase
    @Environment(\.accessibilityVoiceOverEnabled) private var voiceOver

    var body: some View {
        self.content
            .navigationTitle(self.pageTitle)
            // The ledger's name, unless the title already is (before the page reports).
            .navigationSubtitle(self.session?.info.title.isEmpty == false ? self.ledgerName : "")
            .navigationBarTitleDisplayMode(.inline)
            // Back is the page's (overlay, then in-app history), then home.
            .navigationBarBackButtonHidden(true)
            .toolbar { self.toolbar }
            .toolbarVisibility(self.barHidden ? .hidden : .visible, for: .navigationBar)
            .statusBarHidden(self.barHidden)
            .persistentSystemOverlays(self.barHidden ? .hidden : .automatic)
            .animation(.easeInOut(duration: 0.2), value: self.barHidden)
            .onChange(of: self.fillsScreen, initial: true) { _, fills in self.awake.wanted = fills }
            .onAppear { self.awake.start() }
            .task(id: ShownSession(id: self.session.map(ObjectIdentifier.init), active: self.scenePhase == .active)) {
                guard self.scenePhase == .active else { return }
                await self.session?.refreshWhileShown()
            }
            .onReceive(NotificationCenter.default.publisher(for: UIApplication.significantTimeChangeNotification)) { _ in
                self.session?.dayChanged()
            }
            .sheet(item: self.$pickedFolder) { folder in
                JournalChooser(folder: folder) { mainFile in
                    Task { await self.becomeFolder(folder, mainFile: mainFile) }
                }
            }
            .task(id: self.route) { await self.open() }
            .onChange(of: self.error ?? self.needsFolder ?? self.needsLocate?.message) { _, problem in
                self.model.openProblem = problem
            }
            .onDisappear {
                self.awake.stop()
                if let session { self.model.close(session) }
            }
    }

    @ViewBuilder
    private var content: some View {
        if let session {
            WebView(session.page)
                // Back is the bar's button; WebKit's edge swipes would walk the
                // web history behind the SPA's back.
                .webViewBackForwardNavigationGestures(.disabled)
                // The page never pans sideways (body clips at the viewport),
                // so a diagonal drag must not rubber-band it either:
                // horizontal bounce only when the content is actually wider,
                // as MBR does. Vertical keeps the usual bounce.
                .scrollBounceBehavior(.basedOnSize, axes: .horizontal)
                // …and a swipe in from the left edge is that same back.
                .gesture(EdgeSwipe(edge: .left, isEnabled: true) {
                    Haptics.play(NativeHapticStyle.light.rawValue)
                    self.back()
                })
                // A pinch steps the SPA's UI scale (the page reflows); WebKit's
                // own page zoom is off (NativeBridge's viewport script).
                .gesture(PinchToScale { direction in
                    Haptics.play(NativeHapticStyle.light.rawValue)
                    Task { await NativeBridge.zoom(direction, in: session.page) }
                })
                // Edge to edge: the page scrolls under the home indicator. That
                // zeroes `env(safe-area-inset-bottom)` inside the page, so the
                // inset is measured here and handed over (`--ll-native-bottom`).
                .ignoresSafeArea(edges: .bottom)
                // Read from the window: inside a view that ignores the safe
                // area SwiftUI reports 0 too. Re-read whenever the size
                // changes (rotation, split view).
                .background {
                    GeometryReader { proxy in
                        // The bar stays over a page that fills the screen
                        // (VoiceOver, a problem): then the page starts below it.
                        let pinned = self.barPinned ? proxy.frame(in: .global).minY : nil
                        Color.clear.onChange(of: Edges(size: proxy.size, pinnedTop: pinned), initial: true) { _, edges in
                            var insets = Self.windowInsets
                            if let top = edges.pinnedTop { insets.top = max(insets.top, top) }
                            session.setInsets(insets)
                        }
                    }
                }
                .safeAreaInset(edge: .top, spacing: 0) {
                    if let problem = session.refreshProblem {
                        RefreshProblemBanner(
                            message: problem,
                            locate: session.refreshNeedsLocate.isEmpty ? nil : { self.reopen() }
                        ) { session.refreshProblem = nil }
                    }
                }
        } else if self.lockedOut {
            ContentUnavailableView {
                Label("\(self.ledgerName) Is Locked", systemImage: AppLock.methodSymbol)
            } description: {
                Text("Unlock with \(AppLock.methodName) to open it.")
            } actions: {
                Button("Unlock") { Task { await self.open() } }
                    .buttonStyle(.borderedProminent)
            }
        } else if let needsFolder {
            ContentUnavailableView {
                Label("This Journal Includes Other Files", systemImage: "folder.badge.questionmark")
            } description: {
                Text(needsFolder)
            } actions: {
                Button("Grant Folder Access…") { self.grantFolder() }
                    .buttonStyle(.borderedProminent)
            }
        } else if let needsLocate {
            LocateView(
                needs: needsLocate,
                locate: { item in self.locate(item) },
                tryAgain: { Task { await self.open() } }
            )
        } else if let error {
            ContentUnavailableView {
                Label("Could Not Open \(self.ledgerName)", systemImage: "exclamationmark.triangle")
            } description: {
                Text(error)
            } actions: {
                if self.errorWantsAccess {
                    Button("Allow Access…") { self.allowAccess() }
                        .buttonStyle(.borderedProminent)
                    Button("Try Again") { Task { await self.open() } }
                } else {
                    Button("Try Again") { Task { await self.open() } }
                        .buttonStyle(.borderedProminent)
                }
            }
        } else {
            ProgressView(self.downloading ? "Downloading \(self.ledgerName)…" : "Opening \(self.ledgerName)…")
        }
    }

    @ToolbarContentBuilder
    private var toolbar: some ToolbarContent {
        ToolbarItem(placement: .topBarLeading) {
            Button("Back", systemImage: "chevron.backward") { self.back() }
                .accessibilityHint(
                    "Goes back in the \(self.wording.itemNameLower), or to the \(self.wording.itemNameLower) list"
                )
        }
        if let session {
            // One item, not a `ToolbarItemGroup`: beside a long title an
            // iPhone folds a group into a single overflow menu.
            ToolbarItem(placement: .topBarTrailing) {
                HStack(spacing: 4) {
                    LedgerMenu(
                        session: session,
                        switchLabel: "Switch \(self.wording.itemName)",
                        items: self.model.config.menuItems(session),
                        awake: session.info.immersive ? self.awake : nil,
                        open: self.$menuOpen,
                        switchLedger: { self.model.showHome() }
                    )
                }
                .labelStyle(.iconOnly)
            }
        }
    }

    private var ledger: SavedBooks? {
        guard case let .ledger(id) = self.route else { return nil }
        return self.store.ledger(id)
    }

    private var wording: ShellWording {
        self.model.config.wording
    }

    private var ledgerName: String {
        self.ledger?.name ?? self.wording.itemName
    }

    /// The page's section, else the ledger's name.
    private var pageTitle: String {
        let reported = self.session?.info.title ?? ""
        return reported.isEmpty ? self.ledgerName : reported
    }

    /// The bar stays though the page asked for it to go.
    private var barPinned: Bool {
        self.voiceOver || self.session?.refreshProblem != nil
    }

    private var barHidden: Bool {
        guard let session else { return false }
        return session.info.chromeHidden && !self.barPinned && !self.menuOpen
    }

    /// A page filling the screen, in front: the screen may be kept on.
    private var fillsScreen: Bool {
        self.session?.info.immersive == true && self.scenePhase == .active
    }

    // MARK: Actions

    private func back() {
        guard let session else {
            self.model.showHome()
            return
        }
        Task {
            if await NativeBridge.back(in: session.page) { return }
            self.model.showHome()
        }
    }

    private func open() async {
        guard self.session == nil, let ledger else {
            if self.ledger == nil { self.error = "This \(self.wording.itemNameLower) is no longer in the list." }
            return
        }
        self.error = nil
        self.model.openProblem = nil
        self.errorWantsAccess = false
        self.needsFolder = nil
        self.needsLocate = nil
        self.downloading = false
        // Face ID / passcode first: nothing is read until it passes.
        // Unless the log sheet is all that shows of it: then the cover
        // stays on until the sheet closes.
        if self.model.logsWithoutUnlock(ledger) {
            self.model.lock.cover()
        } else if ledger.requiresUnlock {
            let unlocked = await self.model.lock.authenticate(reason: "Unlock \(ledger.name)")
            // The answer is to books no longer on screen.
            if Task.isCancelled { return }
            guard unlocked else {
                self.lockedOut = true
                self.model.openProblem = "\(ledger.name) is locked."
                return
            }
        }
        self.lockedOut = false
        // A journal whose files are still in the cloud: their downloads were
        // requested; open again until they land (about two minutes).
        for attempt in 0 ..< 60 {
            do {
                let opened = try await model.open(ledger)
                self.session = opened
                self.downloading = false
                await opened.start(path: self.model.takeNextPage())
                return
            } catch is CancellationError {
                return
            } catch let EngineOpenError.notDownloaded(paths) {
                self.downloading = true
                if attempt == 0 { Log.info("open: waiting for \(paths.count) file(s) to download") }
                try? await Task.sleep(for: .seconds(2))
                if Task.isCancelled { return }
            } catch let EngineOpenError.needsFolder(message) {
                self.needsFolder = message
                return
            } catch let EngineOpenError.needsLocate(items, message) {
                Log.info("open: \(items.count) include(s) outside the folder to locate")
                self.needsLocate = NeedsLocate(items: items, message: message)
                return
            } catch let error as BooksAccessError {
                self.error = error.localizedDescription
                self.errorWantsAccess = error.wantsAccess
                Log.info("open failed: \(error)")
                return
            } catch {
                self.error = Self.describe(error)
                Log.info("open failed: \(error)")
                return
            }
        }
        self.downloading = false
        self.error = "The journal's files have not finished downloading. Try again when they have."
    }

    /// "Allow Access…": this app's own grant, then open again.
    private func allowAccess() {
        guard let ledger else { return }
        Task {
            if await AllowAccess.run(ledger, store: self.store) {
                await self.open()
            } else if let problem = self.store.lastError {
                self.error = problem
            }
        }
    }

    /// Locate… for one include: the picker for a file or a folder, opening
    /// in the books' folder (links usually point near it), then the pick is
    /// saved on the entry. Once every item has a pick, open again.
    private func locate(_ item: LocateItem) {
        guard let ledger else { return }
        let start = ledger.savedFolder
        let picked: (URL?) -> Void = { url in
            guard let url else { return }
            Task {
                // A failure is the store's `lastError`, shown on the list.
                guard await self.store.locate(ledger.id, path: item.path, url: url) else { return }
                self.needsLocate?.located.insert(item.path)
                if self.needsLocate?.isComplete == true { await self.open() }
            }
        }
        switch item.kind {
        case .file: DocumentPicker.pickIncluded(start: start, done: picked)
        case .folder: DocumentPicker.pickFolder(start: start, done: picked)
        }
    }

    /// The refresh banner's Locate…: close the session and open again, which
    /// asks for what the journal now needs.
    private func reopen() {
        if let session {
            self.model.close(session)
            self.session = nil
        }
        Task { await self.open() }
    }

    /// Grant Folder Access: the folder picker, opening beside the journal.
    private func grantFolder() {
        guard let ledger else { return }
        let file = URL(filePath: ledger.location)
        DocumentPicker.pickFolder(start: file.deletingLastPathComponent()) { url in
            guard let url else { return }
            let access = ScopedAccess(url: url, scoped: url.startAccessingSecurityScopedResource())
            let picked = PickedFolder(access: access, replacing: ledger.id)
            if let relative = relativePath(of: file, in: url) {
                Task { await self.becomeFolder(picked, mainFile: relative) }
            } else {
                // Somewhere else: let the user pick the journal inside it.
                self.pickedFolder = picked
            }
        }
    }

    /// The file ledger now opens through `folder`; open it again.
    private func becomeFolder(_ folder: PickedFolder, mainFile: String) async {
        guard await self.store.add(folder: folder.access.url, mainFile: mainFile, replacing: folder.replacing) != nil
        else { return }
        await self.open()
    }

    /// The key window's safe-area insets (the notch, the home indicator), pt.
    private static var windowInsets: UIEdgeInsets {
        let scenes = UIApplication.shared.connectedScenes.compactMap { $0 as? UIWindowScene }
        let window = scenes.flatMap(\.windows).first(where: \.isKeyWindow) ?? scenes.first?.windows.first
        return window?.safeAreaInsets ?? .zero
    }

    static func describe(_ error: Error) -> String {
        error.localizedDescription
    }
}

/// What `refreshWhileShown` runs for.
private struct ShownSession: Equatable {
    let id: ObjectIdentifier?
    let active: Bool
}

/// What the page's insets are measured again for.
private struct Edges: Equatable {
    let size: CGSize
    let pinnedTop: CGFloat?
}

/// What an open asked the user to locate, and what has been picked so far
/// this time.
private struct NeedsLocate {
    let items: [LocateItem]
    let message: String
    var located: Set<String> = []

    var isComplete: Bool {
        self.items.allSatisfy { self.located.contains($0.path) }
    }
}

/// "This journal includes files outside the folder": one Locate… button per
/// include, by its name in the folder (a folder or a file), with the file the
/// link pointed at as a hint. Opens again by itself once each has a pick.
private struct LocateView: View {
    let needs: NeedsLocate
    let locate: (LocateItem) -> Void
    let tryAgain: () -> Void

    var body: some View {
        ContentUnavailableView {
            Label("Files Outside This Folder", systemImage: "link.badge.plus")
        } description: {
            Text(self.needs.message)
        } actions: {
            VStack(spacing: 10) {
                ForEach(self.needs.items, id: \.path) { item in
                    let done = self.needs.located.contains(item.path)
                    Button {
                        self.locate(item)
                    } label: {
                        VStack(spacing: 2) {
                            Label(
                                "Locate \(item.path)\(item.kind == .folder ? " Folder" : "")…",
                                systemImage: done ? "checkmark.circle.fill"
                                    : item.kind == .folder ? "folder" : "doc.text"
                            )
                            if let hint = item.hint, hint != (item.path as NSString).lastPathComponent {
                                Text("It linked to \u{201C}\(hint)\u{201D}").font(.caption)
                            }
                        }
                    }
                    .buttonStyle(.bordered)
                }
                Button("Try Again", action: self.tryAgain)
            }
        }
    }
}

/// "The journal no longer reads": shown over the page after a refresh that
/// failed; the last good snapshot stays on screen. `locate`, when the journal
/// now includes files outside its folder, reopens to ask for them.
private struct RefreshProblemBanner: View {
    let message: String
    var locate: (() -> Void)?
    let dismiss: () -> Void

    var body: some View {
        HStack(alignment: .top, spacing: 8) {
            Image(systemName: "exclamationmark.triangle.fill").foregroundStyle(.yellow)
            VStack(alignment: .leading, spacing: 2) {
                Text("Showing the last version that loaded").font(.footnote.bold())
                Text(self.message).font(.caption).lineLimit(4)
                if let locate {
                    Button("Locate…", action: locate).font(.footnote.bold())
                }
            }
            Spacer(minLength: 0)
            Button("Dismiss", systemImage: "xmark", action: self.dismiss)
                .labelStyle(.iconOnly)
                .font(.footnote)
        }
        .padding(10)
        .background(.yellow.opacity(0.15))
        .background(.background)
        .accessibilityElement(children: .combine)
    }
}

/// A swipe in from one screen edge: UIKit's `UIScreenEdgePanGestureRecognizer`
/// (as MBR's app does), so it begins only at the edge and follows the system's
/// own edge rules. Attached to the web view as an extra recognizer, not drawn
/// over it: a touch that does not start at the edge, a tap and a vertical
/// scroll all reach the page untouched.
///
/// It fires once per swipe, as soon as the drag is clearly inward and
/// horizontal (or on a short, fast flick at the end); once it fires, UIKit
/// cancels the page's touches, so a journal card under the finger springs back
/// rather than taking the drag as its own swipe.
private struct EdgeSwipe: UIGestureRecognizerRepresentable {
    /// `.left` or `.right`.
    let edge: UIRectEdge
    let isEnabled: Bool
    let action: () -> Void

    /// Inward distance, in points, at which a drag counts.
    private static let distance: CGFloat = 40
    /// A flick: this inward speed (pt/s) at the end, over at least `flickDistance`.
    private static let flickSpeed: CGFloat = 400
    private static let flickDistance: CGFloat = 16

    final class Coordinator: NSObject, UIGestureRecognizerDelegate {
        var fired = false

        /// Alongside the web view's own recognizers, so it never waits on
        /// (or blocks) scrolling and selection.
        func gestureRecognizer(
            _: UIGestureRecognizer,
            shouldRecognizeSimultaneouslyWith _: UIGestureRecognizer
        ) -> Bool {
            true
        }
    }

    func makeCoordinator(converter _: CoordinateSpaceConverter) -> Coordinator {
        Coordinator()
    }

    func makeUIGestureRecognizer(context: Context) -> UIScreenEdgePanGestureRecognizer {
        let recognizer = UIScreenEdgePanGestureRecognizer()
        recognizer.edges = self.edge
        recognizer.delegate = context.coordinator
        recognizer.isEnabled = self.isEnabled
        return recognizer
    }

    func updateUIGestureRecognizer(_ recognizer: UIScreenEdgePanGestureRecognizer, context _: Context) {
        recognizer.isEnabled = self.isEnabled
    }

    func handleUIGestureRecognizerAction(_ recognizer: UIScreenEdgePanGestureRecognizer, context: Context) {
        let view = recognizer.view
        // Inward is +x from the left edge, -x from the right.
        let sign: CGFloat = self.edge == .right ? -1 : 1
        let inward = recognizer.translation(in: view).x * sign
        let across = abs(recognizer.translation(in: view).y)
        let horizontal = inward > across * 1.5
        switch recognizer.state {
        case .began:
            context.coordinator.fired = false
        case .changed:
            if !context.coordinator.fired, horizontal, inward >= Self.distance {
                context.coordinator.fired = true
                self.action()
            }
        case .ended:
            let speed = recognizer.velocity(in: view).x * sign
            if !context.coordinator.fired, horizontal, inward >= Self.flickDistance, speed >= Self.flickSpeed {
                context.coordinator.fired = true
                self.action()
            }
        default:
            break
        }
    }
}

/// A pinch steps the SPA's interface scale: one step in or out each
/// time the fingers spread or close by `PinchSteps.ratio` since the last step,
/// so a long pinch walks several steps and the page reflows at each rather
/// than magnifying. Recognized alongside the web view's own gestures.
private struct PinchToScale: UIGestureRecognizerRepresentable {
    let step: (PinchSteps.Direction) -> Void

    final class Coordinator: NSObject, UIGestureRecognizerDelegate {
        var steps = PinchSteps()

        func gestureRecognizer(
            _: UIGestureRecognizer,
            shouldRecognizeSimultaneouslyWith _: UIGestureRecognizer
        ) -> Bool {
            true
        }
    }

    func makeCoordinator(converter _: CoordinateSpaceConverter) -> Coordinator {
        Coordinator()
    }

    func makeUIGestureRecognizer(context: Context) -> UIPinchGestureRecognizer {
        let recognizer = UIPinchGestureRecognizer()
        recognizer.delegate = context.coordinator
        return recognizer
    }

    func handleUIGestureRecognizerAction(_ recognizer: UIPinchGestureRecognizer, context: Context) {
        switch recognizer.state {
        case .began:
            context.coordinator.steps = PinchSteps()
        case .changed:
            for direction in context.coordinator.steps.advance(to: recognizer.scale) {
                self.step(direction)
            }
        default:
            break
        }
    }
}
