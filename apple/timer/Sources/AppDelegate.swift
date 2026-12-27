import AppKit
import TimerFFI

/// The app: the status item, the panel, the menu, the toast, the global keys
/// and Settings, all over one `TimerCore`. The core owns every rule (which
/// account a slot means, what a toggle does, what the title says); this only
/// calls it and shows what it returns.
@MainActor
final class AppDelegate: NSObject, NSApplicationDelegate, PanelActions, SettingsHost {
    private var core: TimerCore?
    private var state: TimerState?
    private var settings: TimerSettings?
    private var statusItem: NSStatusItem?
    private let panel = PanelController()
    private let toast = Toast()
    private let hotKeys = HotKeys()
    private var settingsWindow: SettingsWindowController?
    private var tick: Timer?
    private var observers: [(center: NotificationCenter, token: any NSObjectProtocol)] = []
    private(set) var hotKeyFailures: [String] = []
    /// While Settings' key recorder listens: no global key is registered, and
    /// a save meanwhile doesn't register them again.
    private var hotKeysSuspended = false
    /// What the global keys are registered as; nil while none are.
    private var registeredKeys: KeyRegistration?
    /// When the system last said it is logging out, restarting or shutting
    /// down (`willPowerOffNotification`). A quit soon after never asks; a
    /// logout cancelled a while ago doesn't stop the question.
    private var poweringOffAt: Date?

    private struct KeyRegistration: Equatable {
        var activation: KeyCombo
        var directKeys: Bool
    }

    private static let welcomedKey = "welcomed"
    /// What the Invoicer launches the Timer with when it is asked to show it
    /// (`OPEN_PANEL_ARG` in `invoicer/crates/ledgeline-invoicer/src/app/timer.rs`).
    /// A running Timer never gets it: that open reaches
    /// `applicationShouldHandleReopen` instead.
    private static let openPanelArgument = "--open-panel"

    // MARK: Lifecycle

    func applicationDidFinishLaunching(_ notification: Notification) {
        let bundle = Bundle.main
        Log.app.info("launched \(bundle.object(forInfoDictionaryKey: "CFBundleShortVersionString") as? String ?? "?", privacy: .public) from \(bundle.bundlePath, privacy: .public)")
        if quitIfAlreadyRunning() { return }

        installMainMenu()
        setUpStatusItem()

        let core = TimerCore.open()
        self.core = core
        panel.actions = self
        hotKeys.onAction = { [weak self] action in self?.hotKey(action) }
        applySettings()
        core.watch(listener: ChangeListener { [weak self] change, state in
            // Called on the core's watcher thread; the UI is the main thread's.
            DispatchQueue.main.async {
                MainActor.assumeIsolated { self?.changedElsewhere(change, state) }
            }
        })
        refresh()

        // The clock may have moved (a wake, a change of the clock, midnight),
        // or the volume the books are on came back.
        refresh(on: [NSWorkspace.didWakeNotification, NSWorkspace.didMountNotification], from: NSWorkspace.shared.notificationCenter)
        refresh(on: [.NSSystemClockDidChange, .NSCalendarDayChanged], from: .default)
        let workspace = NSWorkspace.shared.notificationCenter
        let powerOff = workspace.addObserver(forName: NSWorkspace.willPowerOffNotification, object: nil, queue: .main) { [weak self] _ in
            MainActor.assumeIsolated { self?.poweringOffAt = Date() }
        }
        observers.append((workspace, powerOff))

        // The panel opens for the welcome, until it has been seen once, and
        // for a launch the Invoicer asked to show the Timer (`--open-panel`).
        // Any other launch (the Invoicer's window starting it, Start at
        // login) opens nothing.
        let welcome = !UserDefaults.standard.bool(forKey: Self.welcomedKey)
        if welcome || ProcessInfo.processInfo.arguments.contains(Self.openPanelArgument) {
            // The status item has no place on screen for about a second after
            // it is created; open under it once it has one.
            Task { @MainActor [weak self] in
                try? await Task.sleep(for: .milliseconds(1200))
                self?.openPanel()
            }
        }
    }

    /// Launched again while running (the Invoicer's "Open the menu bar
    /// timer" and Open Menu Bar Timer, a double-click): open the panel.
    func applicationShouldHandleReopen(_ sender: NSApplication, hasVisibleWindows flag: Bool) -> Bool {
        Log.app.info("reopened")
        if !panel.isOpen { openPanel() }
        return false
    }

    /// Every quit (the panel's foot, the right-click menu, Activity
    /// Monitor's Quit) asks first while my timer runs, since one left running
    /// keeps counting. Others' running timers don't count. Never during a
    /// logout, restart or shutdown, which a question would hold up: the timer
    /// keeps running in the time file then. Nor before the core is open (a
    /// second copy quitting itself).
    func applicationShouldTerminate(_ sender: NSApplication) -> NSApplication.TerminateReply {
        guard !systemIsQuitting, let core, let running = core.state().running else { return .terminateNow }
        panel.close()
        NSApp.activate() // LSUIElement: the alert would open behind the frontmost app
        let alert = NSAlert()
        alert.messageText = "Stop the timer before quitting?"
        alert.informativeText = "\(Text.running(running))\n\nA timer left running keeps counting, and the Invoicer still shows it."
        alert.addButton(withTitle: "Stop and Quit") // the first: Return
        alert.addButton(withTitle: "Quit and Keep It Running")
        alert.addButton(withTitle: "Cancel").keyEquivalent = "\u{1b}"
        switch alert.runModal() {
        case .alertFirstButtonReturn:
            return stopBeforeQuitting(core)
        case .alertSecondButtonReturn:
            return .terminateNow
        default:
            return .terminateCancel
        }
    }

    /// Whether this quit is the system's (a logout, restart or shutdown): its
    /// quit Apple event gives a reason (`kAEQuitReason`), which a quit of our
    /// own (the panel's foot, the menu) never has; or the system said it is
    /// powering off within the last minute.
    private var systemIsQuitting: Bool {
        if let event = NSAppleEventManager.shared().currentAppleEvent,
           event.eventClass == AEEventClass(kCoreEventClass),
           event.eventID == AEEventID(kAEQuitApplication),
           event.attributeDescriptor(forKeyword: AEKeyword(kAEQuitReason)) != nil {
            return true
        }
        return poweringOffAt.map { Date().timeIntervalSince($0) < 60 } ?? false
    }

    /// Stop and Quit: the core's stop, with no toast (the app is going). A
    /// stop that fails says why and the Timer stays, so it never quits with
    /// the stop undone.
    private func stopBeforeQuitting(_ core: TimerCore) -> NSApplication.TerminateReply {
        do {
            _ = try core.stop()
            return .terminateNow
        } catch {
            Log.app.error("stop before quitting failed: \(error.timerMessage, privacy: .public)")
            refresh() // a refusal answers no state
            let failed = NSAlert()
            failed.alertStyle = .warning
            failed.messageText = "Couldn't stop the timer"
            failed.informativeText = error.timerMessage
            failed.runModal()
            return .terminateCancel
        }
    }

    func applicationWillTerminate(_ notification: Notification) {
        core?.unwatch()
        for (center, token) in observers {
            center.removeObserver(token)
        }
        observers.removeAll()
    }

    func applicationSupportsSecureRestorableState(_ app: NSApplication) -> Bool { true }

    /// macOS routes a second launch of the same bundle to `reopen`; this
    /// catches a second COPY (a development build beside the installed one).
    private func quitIfAlreadyRunning() -> Bool {
        let me = ProcessInfo.processInfo.processIdentifier
        let others = NSRunningApplication.runningApplications(withBundleIdentifier: Bundle.main.bundleIdentifier ?? "")
            .filter { $0.processIdentifier != me }
        guard let other = others.first else { return false }
        Log.app.error("already running (pid \(other.processIdentifier), \(other.bundleURL?.path ?? "?", privacy: .public)); quitting")
        NSApp.terminate(nil)
        return true
    }

    // MARK: State

    /// Reads the core afresh and shows what it says.
    private func refresh(settingsToo: Bool = true) {
        guard let core else { return }
        show(core.state(), settingsToo: settingsToo)
    }

    /// Shows a state the core handed over (a read, a write's answer, the
    /// listener's): the menu bar, the panel, and Settings unless this is a
    /// tick (nothing there counts minutes). Then waits for the next look the
    /// state asks for.
    private func show(_ state: TimerState, settingsToo: Bool = true) {
        self.state = state
        updateStatusItem(state)
        panel.update(state: state)
        if settingsToo, settingsWindow?.isVisible == true { settingsWindow?.refresh(state: state) }
        scheduleTick(in: state.refreshInSeconds)
    }

    /// The next look, when the core asks for one: the running figure's next
    /// minute, or a retry while the books can't be used (a volume not
    /// mounted yet). One one-shot timer at a time, in `.common` mode so it
    /// fires while a menu is open too.
    private func scheduleTick(in seconds: Double?) {
        tick?.invalidate()
        tick = nil
        guard let seconds else { return }
        let timer = Timer(timeInterval: max(0.5, seconds + 0.05), repeats: false) { [weak self] _ in
            MainActor.assumeIsolated { self?.refresh(settingsToo: false) }
        }
        timer.tolerance = 0.5
        RunLoop.main.add(timer, forMode: .common)
        tick = timer
    }

    /// Re-reads on each of `names`. Blocks on the main queue, not selectors:
    /// `NSCalendarDayChanged` and `NSSystemClockDidChange` are posted on
    /// whatever thread noticed, and a main-actor method called there by
    /// selector traps (Swift 6 checks the isolation of `@objc` entry points).
    private func refresh(on names: [Notification.Name], from center: NotificationCenter) {
        for name in names {
            let token = center.addObserver(forName: name, object: nil, queue: .main) { [weak self] _ in
                MainActor.assumeIsolated { self?.refresh() }
            }
            observers.append((center, token))
        }
    }

    /// The listener's report, with the state it found: a start, stop or
    /// switch from anywhere (the Invoicer, the CLI, another device), or a
    /// quieter change: the slots, the totals, the settings alone. By the time
    /// it is heard here, a start or stop of our own may have been shown, so
    /// what is shown is read afresh.
    private func changedElsewhere(_ change: TimerChange?, _ state: TimerState) {
        Log.app.info("changed elsewhere: \(change?.text ?? "the books or settings")")
        // ui-prefs.toml is watched too: the Invoicer giving the Timer its
        // books, a hand edit of the key. One read; the keys are registered
        // again only if they changed.
        if let fresh = core?.settings(), fresh != settings { applySettings(fresh) }
        show(core?.state() ?? state)
        if let change, settings?.toast == true {
            toast.show(change.text, on: statusScreen)
        }
    }

    /// Applies the settings (`fresh`, else read now): the keys, the
    /// welcome's key name.
    private func applySettings(_ fresh: TimerSettings? = nil) {
        guard let settings = fresh ?? core?.settings() else { return }
        self.settings = settings
        let (combo, warning) = KeyCombo.activation(settings.hotkey)
        if let warning { Log.app.error("timer.hotkey: \(warning, privacy: .public)") }
        panel.activationDisplay = combo.display
        registerHotKeys(KeyRegistration(activation: combo, directKeys: settings.directKeys))
    }

    /// Registers the global keys when they differ from what is registered,
    /// or some failed last time (whoever held one may have let go): a pin or
    /// the toast saved leaves Carbon alone. Never while the recorder listens.
    private func registerHotKeys(_ keys: KeyRegistration) {
        guard !hotKeysSuspended, keys != registeredKeys || !hotKeyFailures.isEmpty else { return }
        hotKeyFailures = hotKeys.register(activation: keys.activation, directKeys: keys.directKeys)
        registeredKeys = keys
    }

    // MARK: Status item

    private func setUpStatusItem() {
        let item = NSStatusBar.system.statusItem(withLength: NSStatusItem.variableLength)
        statusItem = item
        guard let button = item.button else { return }
        let image = NSImage(systemSymbolName: "stopwatch", accessibilityDescription: "Ledgeline Timer")
        image?.isTemplate = true
        button.image = image
        button.imagePosition = .imageOnly
        button.font = .monospacedDigitSystemFont(ofSize: NSFont.systemFontSize, weight: .regular)
        button.target = self
        button.action = #selector(statusItemClicked(_:))
        button.sendAction(on: [.leftMouseUp, .rightMouseUp])
    }

    /// The glyph alone, dimmed, when nothing runs; the glyph and the running
    /// figure otherwise. Plain text, so the menu bar tints it for light and
    /// dark. Only what changed is set: each setter re-lays out the menu bar's
    /// item, and AppKit complains when that lands inside its own first layout.
    private func updateStatusItem(_ state: TimerState) {
        guard let button = statusItem?.button else { return }
        let title = state.title
        let text = title.map(Text.menuBarTitle) ?? ""
        if button.title != text { button.title = text }
        let position: NSControl.ImagePosition = title == nil ? .imageOnly : .imageLeading
        if button.imagePosition != position { button.imagePosition = position }
        if button.appearsDisabled != (title == nil) { button.appearsDisabled = title == nil }
        let tip = if let running = state.running {
            "\(running.label) · since \(running.since)"
        } else {
            "Ledgeline Timer: \(Text.noActiveTimer.lowercased())"
        }
        if button.toolTip != tip { button.toolTip = tip }
    }

    private var statusScreen: NSScreen? { statusItem?.button?.window?.screen }

    @objc private func statusItemClicked(_ sender: NSStatusBarButton) {
        let event = NSApp.currentEvent
        let secondary = event?.type == .rightMouseUp
            || (event?.type == .leftMouseUp && event?.modifierFlags.contains(.control) == true)
        if secondary {
            showMenu()
        } else {
            togglePanel()
        }
    }

    // MARK: The panel

    private func togglePanel() {
        if panel.isOpen {
            panel.close()
        } else {
            openPanel()
        }
    }

    private func openPanel(search: Bool = false) {
        if panel.isOpen {
            if search { panel.openSearch() }
            return
        }
        // Everything, not just the panel: the menu bar too, and the tick if a
        // failed read stopped it.
        refresh()
        guard let state else { return }
        let welcome = !UserDefaults.standard.bool(forKey: Self.welcomedKey)
        panel.open(state: state, welcome: welcome, under: statusItem?.button?.window)
        statusItem?.button?.highlight(true)
        if search, !welcome { panel.openSearch() }
    }

    private func hotKey(_ action: HotKeys.Action) {
        switch action {
        case .activate:
            togglePanel()
        case let .slot(key):
            // ⌃⌥⌘0 opens the account search, as `0` does in the panel.
            if key == 0 {
                openPanel(search: true)
            } else {
                toggleSlot(key)
            }
        case .stop:
            stop()
        }
    }

    // MARK: PanelActions

    func toggleSlot(_ key: UInt8) {
        perform(closingPanel: true) { try $0.toggleSlot(slot: key) }
    }

    func toggleAccount(_ account: TimerAccount) {
        perform(closingPanel: true) { try $0.toggleAccount(account: account.account) }
    }

    func stop() {
        perform(closingPanel: true) { try $0.stop() }
    }

    func adjust(minutes: Int64) {
        perform(closingPanel: false) { try $0.adjust(minutes: minutes) }
    }

    func snap() {
        perform(closingPanel: false) { try $0.snap() }
    }

    /// Runs one change and shows the state it answers, then toasts what the
    /// core says it did (when the toast is on), or why it did nothing or
    /// couldn't (always: a key that did nothing must say so, the toast off
    /// or not).
    private func perform(closingPanel: Bool, _ action: (TimerCore) throws -> TimerOutcome) {
        guard let core else { return }
        if closingPanel { panel.close() }
        do {
            let outcome = try action(core)
            show(outcome.state)
            if settings?.toast == true || outcome.change.kind == .nothing {
                toast.show(outcome.change.text, on: statusScreen)
            }
        } catch {
            Log.app.error("action failed: \(error.timerMessage, privacy: .public)")
            refresh() // a refusal answers no state
            showError(error.timerMessage)
        }
    }

    func saveNote(_ note: String, for account: String) throws {
        guard let core else { return }
        do {
            show(try core.setNote(account: account, note: note))
        } catch {
            Log.app.error("note not saved: \(error.timerMessage, privacy: .public)")
            refresh() // a refusal answers no state
            throw error
        }
    }

    /// Every error's toast: it stays long enough to read.
    func showError(_ message: String) {
        toast.show(message, on: statusScreen, for: Toast.long)
    }

    func searchAccounts(_ query: String) -> [TimerAccount] {
        core?.accounts(query: query) ?? []
    }

    func openInvoicer() {
        panel.close()
        Places.openInvoicer(books: state?.books ?? settings?.books) { [weak self] in self?.showError($0) }
    }

    func openSettings() {
        panel.close()
        guard let core else { return }
        let controller = settingsWindow ?? SettingsWindowController(core: core, host: self)
        settingsWindow = controller
        controller.show()
    }

    /// Asks first while my timer runs (`applicationShouldTerminate`).
    func quit() {
        NSApp.terminate(nil)
    }

    func chooseBooks() {
        panel.close()
        chooseBooks(for: nil)
    }

    func setStartAtLogin(_ on: Bool) {
        do {
            try LoginItem.set(on)
        } catch {
            Log.app.error("start at login: \(error.localizedDescription, privacy: .public)")
            showError("Couldn't change Start at login: \(error.localizedDescription)")
        }
    }

    func finishWelcome() {
        UserDefaults.standard.set(true, forKey: Self.welcomedKey)
    }

    func panelDidClose() {
        statusItem?.button?.highlight(false)
    }

    func isOnStatusItem(_ point: NSPoint) -> Bool {
        statusItem?.button?.window?.frame.contains(point) ?? false
    }

    // MARK: SettingsHost

    func settingsDidChange() {
        applySettings()
        refresh(settingsToo: false) // Settings refreshes itself after a save
    }

    func suspendHotKeys(_ suspended: Bool) {
        hotKeysSuspended = suspended
        if suspended {
            hotKeys.unregisterAll()
            registeredKeys = nil
        } else {
            applySettings()
        }
    }

    /// The books: a journal file. The choice is saved at once; the core opens
    /// the new books when `books` changes.
    func chooseBooks(for window: NSWindow?) {
        guard let core else { return }
        let open = NSOpenPanel()
        open.title = "Choose the books to time"
        open.message = "Choose the main journal of the books."
        open.prompt = "Choose"
        open.canChooseFiles = true
        open.canChooseDirectories = false
        open.allowsMultipleSelection = false
        if let books = settings?.books {
            open.directoryURL = URL(fileURLWithPath: books).deletingLastPathComponent()
        }
        let apply: (NSApplication.ModalResponse) -> Void = { [weak self] response in
            guard response == .OK, let url = open.url, let self else { return }
            var settings = core.settings()
            settings.books = url.path
            do {
                try core.saveSettings(settings: settings)
            } catch {
                self.showError(error.timerMessage)
            }
            self.applySettings()
            self.refresh() // Settings too, when it's open
        }
        NSApp.activate()
        if let window {
            open.beginSheetModal(for: window) { response in
                MainActor.assumeIsolated { apply(response) }
            }
        } else {
            apply(open.runModal())
        }
    }

    // MARK: The right-click menu

    private func showMenu() {
        panel.close()
        guard let statusItem else { return }
        // Attached only for this click: left attached, it would take every
        // left click too.
        statusItem.menu = buildMenu()
        statusItem.button?.performClick(nil)
        statusItem.menu = nil
    }

    private func buildMenu() -> NSMenu {
        let menu = NSMenu()
        menu.autoenablesItems = false
        let running = state?.running
        let line = NSMenuItem(title: running.map(Text.running) ?? Text.noActiveTimer, action: nil, keyEquivalent: "")
        line.isEnabled = false
        menu.addItem(line)
        let stop = NSMenuItem(title: "Stop", action: #selector(stopFromMenu), keyEquivalent: "")
        stop.target = self
        stop.isEnabled = running != nil
        menu.addItem(stop)
        menu.addItem(.separator())
        menu.addItem(item("Open Invoicer", #selector(openInvoicerFromMenu)))
        menu.addItem(item("Settings…", #selector(openSettingsFromMenu)))
        menu.addItem(.separator())
        menu.addItem(item("Quit Ledgeline Timer", #selector(quitFromMenu)))
        return menu
    }

    private func item(_ title: String, _ action: Selector) -> NSMenuItem {
        let item = NSMenuItem(title: title, action: action, keyEquivalent: "")
        item.target = self
        return item
    }

    @objc private func stopFromMenu() { stop() }
    @objc private func openInvoicerFromMenu() { openInvoicer() }
    @objc private func openSettingsFromMenu() { openSettings() }
    @objc private func quitFromMenu() { quit() }

    // MARK: The hidden main menu

    /// Never shown (LSUIElement), but it is what routes ⌘, to Settings, ⌘W
    /// to the Settings window and ⌘C/⌘V/⌘A/⌘Z to the note and search fields,
    /// in the panel too. No ⌘Q: in the panel it would quit the timer while
    /// you think you are in another app.
    private func installMainMenu() {
        let main = NSMenu()

        let appMenu = NSMenu(title: "Ledgeline Timer")
        appMenu.addItem(withTitle: "Settings…", action: #selector(openSettingsFromMenu), keyEquivalent: ",").target = self
        let appItem = NSMenuItem()
        appItem.submenu = appMenu
        main.addItem(appItem)

        let edit = NSMenu(title: "Edit")
        edit.addItem(withTitle: "Undo", action: Selector(("undo:")), keyEquivalent: "z")
        edit.addItem(withTitle: "Redo", action: Selector(("redo:")), keyEquivalent: "z").keyEquivalentModifierMask = [.command, .shift]
        edit.addItem(.separator())
        edit.addItem(withTitle: "Cut", action: #selector(NSText.cut(_:)), keyEquivalent: "x")
        edit.addItem(withTitle: "Copy", action: #selector(NSText.copy(_:)), keyEquivalent: "c")
        edit.addItem(withTitle: "Paste", action: #selector(NSText.paste(_:)), keyEquivalent: "v")
        edit.addItem(withTitle: "Select All", action: #selector(NSText.selectAll(_:)), keyEquivalent: "a")
        let editItem = NSMenuItem()
        editItem.submenu = edit
        main.addItem(editItem)

        let windowMenu = NSMenu(title: "Window")
        windowMenu.addItem(withTitle: "Close", action: #selector(NSWindow.performClose(_:)), keyEquivalent: "w")
        let windowItem = NSMenuItem()
        windowItem.submenu = windowMenu
        main.addItem(windowItem)

        NSApp.mainMenu = main
    }
}

/// Hands the core's change reports to a closure. The core calls it on its
/// watcher thread.
final class ChangeListener: TimerListener {
    private let deliver: @Sendable (TimerChange?, TimerState) -> Void

    init(_ deliver: @escaping @Sendable (TimerChange?, TimerState) -> Void) {
        self.deliver = deliver
    }

    func onChange(change: TimerChange?, state: TimerState) {
        deliver(change, state)
    }
}
