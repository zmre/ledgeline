import AppKit
import TimerFFI

/// What Settings needs from the app beyond `TimerCore`.
@MainActor
protocol SettingsHost: AnyObject {
    /// After any saved change: re-register the keys, refresh the menu bar.
    func settingsDidChange()
    /// The keys that failed to register, as "⌃⌥⌘T: already taken".
    var hotKeyFailures: [String] { get }
    func suspendHotKeys(_ suspended: Bool)
    func chooseBooks(for window: NSWindow?)
}

/// The Settings window. Every setting except Start at login is a field of
/// `TimerSettings`, saved through `TimerCore.saveSettings`; pins go through
/// `TimerCore.setPin`. Start at login is macOS's own record (`LoginItem`).
@MainActor
final class SettingsWindowController: NSObject, NSWindowDelegate {
    private let core: TimerCore
    private weak var host: SettingsHost?
    private let window: NSWindow

    private let booksPath = UI.label("", size: 12)
    private let booksStatus = UI.wrapping("", size: 11)
    private let pinsStack = NSStackView()
    private let recorder = KeyRecorder()
    private let keyWarning = UI.wrapping("", size: 11, color: .systemOrange)
    private let directKeys = NSButton(checkboxWithTitle: "⌃⌥⌘1–9 start or stop a slot, ⌃⌥⌘0 searches, ⌃⌥⌘. stops", target: nil, action: nil)
    private let toast = NSButton(checkboxWithTitle: "Show a confirmation", target: nil, action: nil)
    private let runningShows = NSPopUpButton(frame: .zero, pullsDown: false)
    private let login = NSButton(checkboxWithTitle: "Start at login", target: nil, action: nil)
    private let loginStatus = UI.wrapping("", size: 11)
    private let loginSettings = UI.button("Open Login Items…", target: nil, action: #selector(openLoginItems))
    private var popover: NSPopover?
    private var pinRows: [(picker: PinButton, clear: PinButton)] = []

    /// The pins: slots 1 to this (the core's `PINS`); the rest fill with
    /// recent accounts.
    private static let pins: UInt8 = 5

    /// The Invoicer's words for the same choice (its Settings → Appearance).
    private static let runningShowsChoices: [(RunningShows, String)] = [
        (.account, "That account's time today"),
        (.day, "All of today's time"),
        (.session, "This stretch only"),
    ]

    init(core: TimerCore, host: SettingsHost) {
        self.core = core
        self.host = host
        window = NSWindow(
            contentRect: NSRect(x: 0, y: 0, width: 560, height: 480),
            styleMask: [.titled, .closable],
            backing: .buffered,
            defer: true
        )
        super.init()
        window.title = "Ledgeline Timer Settings"
        window.isReleasedWhenClosed = false
        window.delegate = self
        build()
    }

    var isVisible: Bool { window.isVisible }

    func show() {
        refresh()
        NSApp.activate()
        if !window.isVisible { window.center() }
        window.makeKeyAndOrderFront(nil)
    }

    /// Re-reads everything: on open, after each change, and when the timer
    /// changes from elsewhere while the window is open.
    func refresh() {
        let settings = core.settings()
        let state = core.state()

        if let books = settings.books {
            booksPath.stringValue = Text.abbreviated(books)
            booksPath.toolTip = books
        } else {
            booksPath.stringValue = "None chosen"
            booksPath.toolTip = nil
        }
        let trouble = BooksTrouble(state)
        booksStatus.stringValue = trouble?.detail
            ?? state.booksName.map { "\($0)\(state.person.map { " · timing as \($0)" } ?? "")" }
            ?? ""
        booksStatus.textColor = trouble?.isUnusable == true ? .systemRed : .secondaryLabelColor

        updatePins(state)

        let (combo, warning) = KeyCombo.activation(settings.hotkey)
        recorder.combo = combo
        var warnings = host?.hotKeyFailures ?? []
        if let warning { warnings.insert(warning, at: 0) }
        if combo.isSystemShortcut {
            warnings.append("\(combo.display) is also one of macOS's own shortcuts (System Settings → Keyboard → Keyboard Shortcuts).")
        }
        keyWarning.stringValue = warnings.joined(separator: "\n")
        keyWarning.isHidden = warnings.isEmpty

        directKeys.state = settings.directKeys ? .on : .off
        toast.state = settings.toast ? .on : .off
        if let index = Self.runningShowsChoices.firstIndex(where: { $0.0 == settings.runningShows }) {
            runningShows.selectItem(at: index)
        }

        let loginState = LoginItem.state
        login.isEnabled = loginState != .unavailable
        login.state = loginState == .on || loginState == .needsApproval ? .on : .off
        loginStatus.stringValue = LoginItem.explanation
        loginStatus.isHidden = loginStatus.stringValue.isEmpty
        loginSettings.isHidden = loginState != .needsApproval
    }

    // MARK: Layout

    private func build() {
        let choose = UI.button("Choose…", target: self, action: #selector(chooseBooks), small: false)
        booksPath.lineBreakMode = .byTruncatingMiddle
        // As wide as the column's widest control; a longer line wraps.
        booksStatus.preferredMaxLayoutWidth = 360
        booksPath.setContentCompressionResistancePriority(.defaultLow, for: .horizontal)
        let booksRow = UI.row([booksPath, choose], spacing: 8)
        booksRow.alignment = .centerY

        pinsStack.orientation = .vertical
        pinsStack.alignment = .leading
        pinsStack.spacing = 4
        buildPins()

        let resetKey = UI.button("Use ⌃⌥⌘T", target: self, action: #selector(resetKey), small: false)
        let keyRow = UI.row([recorder, resetKey], spacing: 8)
        keyRow.alignment = .centerY
        recorder.onRecord = { [weak self] combo in self?.save { $0.hotkey = combo.text } }
        recorder.onListening = { [weak self] listening in
            self?.host?.suspendHotKeys(listening)
            // Back on: show what registering them again found.
            if !listening { self?.refresh() }
        }
        keyWarning.isHidden = true

        directKeys.target = self
        directKeys.action = #selector(directKeysToggled)
        toast.target = self
        toast.action = #selector(toastToggled)
        runningShows.addItems(withTitles: Self.runningShowsChoices.map(\.1))
        runningShows.target = self
        runningShows.action = #selector(runningShowsChosen)
        login.target = self
        login.action = #selector(loginToggled)
        loginSettings.target = self
        loginSettings.controlSize = .regular

        let grid = NSGridView(views: [
            [Self.heading("Books:"), Self.column([booksRow, booksStatus])],
            [Self.heading("Slots:"), Self.column([pinsStack, UI.label("Slots \(Self.pins + 1)–9 fill with recent accounts, as in the Invoicer.", size: 11, color: .secondaryLabelColor)])],
            [Self.heading("Activation key:"), Self.column([keyRow, UI.label("Opens the panel from any app.", size: 11, color: .secondaryLabelColor), keyWarning])],
            [Self.heading("Direct keys:"), Self.column([directKeys, UI.label("From any app, without the panel.", size: 11, color: .secondaryLabelColor)])],
            [Self.heading("Confirmation:"), Self.column([toast, UI.label("After each start, switch or stop, under the menu bar.", size: 11, color: .secondaryLabelColor)])],
            [Self.heading("Running time:"), Self.column([runningShows, UI.label("Shared with the Invoicer's light, timer button and window title.", size: 11, color: .secondaryLabelColor)])],
            [Self.heading("Login:"), Self.column([login, loginStatus, loginSettings])],
        ])
        grid.rowSpacing = 14
        grid.columnSpacing = 10
        grid.column(at: 0).xPlacement = .trailing
        grid.rowAlignment = .firstBaseline
        for row in 0..<grid.numberOfRows {
            grid.cell(atColumnIndex: 0, rowIndex: row).yPlacement = .top
        }
        grid.translatesAutoresizingMaskIntoConstraints = false

        let content = NSView()
        content.addSubview(grid)
        NSLayoutConstraint.activate([
            grid.leadingAnchor.constraint(equalTo: content.leadingAnchor, constant: 24),
            grid.trailingAnchor.constraint(equalTo: content.trailingAnchor, constant: -24),
            grid.topAnchor.constraint(equalTo: content.topAnchor, constant: 20),
            grid.bottomAnchor.constraint(equalTo: content.bottomAnchor, constant: -24),
        ])
        window.contentView = content
    }

    /// The pin rows, made once (a pin popover stays anchored to its button)
    /// and updated in place.
    private func buildPins() {
        for key in 1...Self.pins {
            let number = UI.figure(String(key), size: 13, weight: .medium)
            number.widthAnchor.constraint(equalToConstant: 14).isActive = true
            let picker = PinButton(slot: key, title: "None", wide: true)
            picker.target = self
            picker.action = #selector(pickPin(_:))
            let clear = PinButton(slot: key, title: "Clear", wide: false)
            clear.target = self
            clear.action = #selector(clearPin(_:))
            let row = UI.row([number, picker, clear], spacing: 8)
            row.alignment = .centerY
            pinsStack.addArrangedSubview(row)
            pinRows.append((picker, clear))
        }
    }

    private func updatePins(_ state: TimerState) {
        let usable = state.books != nil && state.problem == nil
        for (index, row) in pinRows.enumerated() {
            let slot = state.slots.first { $0.key == UInt8(index + 1) && $0.kind == .pinned }
            row.picker.title = slot?.label ?? "None"
            row.picker.toolTip = slot?.account
            row.picker.isEnabled = usable
            row.clear.isEnabled = usable && slot?.account != nil
        }
    }

    private static func heading(_ text: String) -> NSTextField {
        let label = UI.label(text)
        label.alignment = .right
        return label
    }

    private static func column(_ views: [NSView]) -> NSStackView {
        let stack = NSStackView(views: views)
        stack.orientation = .vertical
        stack.alignment = .leading
        stack.spacing = 6
        return stack
    }

    // MARK: Saving

    private func save(_ change: (inout TimerSettings) -> Void) {
        var settings = core.settings()
        change(&settings)
        do {
            try core.saveSettings(settings: settings)
        } catch {
            present(error, doing: "save the settings")
        }
        host?.settingsDidChange()
        refresh()
    }

    private func present(_ error: any Error, doing what: String) {
        Log.app.error("couldn't \(what, privacy: .public): \(error.timerMessage, privacy: .public)")
        let alert = NSAlert()
        alert.messageText = "Couldn't \(what)"
        alert.informativeText = error.timerMessage
        alert.beginSheetModal(for: window)
    }

    // MARK: Actions

    @objc private func chooseBooks() {
        host?.chooseBooks(for: window)
    }

    @objc private func resetKey() {
        recorder.cancel()
        save { $0.hotkey = KeyCombo.defaultActivation.text }
    }

    @objc private func directKeysToggled() {
        save { $0.directKeys = directKeys.state == .on }
    }

    @objc private func toastToggled() {
        save { $0.toast = toast.state == .on }
    }

    @objc private func runningShowsChosen() {
        let index = runningShows.indexOfSelectedItem
        guard Self.runningShowsChoices.indices.contains(index) else { return }
        save { $0.runningShows = Self.runningShowsChoices[index].0 }
    }

    @objc private func loginToggled() {
        do {
            try LoginItem.set(login.state == .on)
        } catch {
            present(error, doing: login.state == .on ? "turn on Start at login" : "turn off Start at login")
        }
        refresh()
    }

    @objc private func openLoginItems() {
        LoginItem.openSystemSettings()
    }

    @objc private func pickPin(_ sender: PinButton) {
        popover?.close()
        let slot = sender.slot
        let search = AccountSearchView(placeholder: "Pin an account to \(slot)", visibleRows: 8) { [weak self] query in
            self?.core.accounts(query: query) ?? []
        }
        let controller = NSViewController()
        let container = NSView()
        search.translatesAutoresizingMaskIntoConstraints = false
        container.addSubview(search)
        NSLayoutConstraint.activate([
            search.leadingAnchor.constraint(equalTo: container.leadingAnchor, constant: 10),
            search.trailingAnchor.constraint(equalTo: container.trailingAnchor, constant: -10),
            search.topAnchor.constraint(equalTo: container.topAnchor, constant: 10),
            search.bottomAnchor.constraint(equalTo: container.bottomAnchor, constant: -10),
            search.widthAnchor.constraint(equalToConstant: 320),
        ])
        controller.view = container
        let popover = NSPopover()
        popover.behavior = .transient
        popover.contentViewController = controller
        search.onPick = { [weak self, weak popover] account in
            popover?.close()
            self?.setPin(slot, account.account)
        }
        search.onCancel = { [weak popover] in popover?.close() }
        self.popover = popover
        popover.show(relativeTo: sender.bounds, of: sender, preferredEdge: .maxY)
        search.reset()
        search.focus()
    }

    @objc private func clearPin(_ sender: PinButton) {
        setPin(sender.slot, nil)
    }

    private func setPin(_ slot: UInt8, _ account: String?) {
        do {
            try core.setPin(slot: slot, account: account)
        } catch {
            present(error, doing: "change slot \(slot)")
        }
        host?.settingsDidChange()
        refresh()
    }

    // MARK: NSWindowDelegate

    func windowWillClose(_ notification: Notification) {
        recorder.cancel()
        popover?.close()
    }
}

/// A button that knows which slot it belongs to.
private final class PinButton: NSButton {
    let slot: UInt8

    init(slot: UInt8, title: String, wide: Bool) {
        self.slot = slot
        super.init(frame: .zero)
        self.title = title
        bezelStyle = .push
        setButtonType(.momentaryPushIn)
        lineBreakMode = .byTruncatingTail
        if wide {
            widthAnchor.constraint(equalToConstant: 240).isActive = true
            alignment = .left
        }
    }

    @available(*, unavailable)
    required init?(coder: NSCoder) { fatalError("not used") }
}
