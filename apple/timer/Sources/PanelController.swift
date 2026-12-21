import AppKit
import TimerFFI

/// What the panel asks of the app. Everything that changes the timer goes
/// through here to `TimerCore`; the panel only shows state and turns keys and
/// clicks into these calls.
@MainActor
protocol PanelActions: AnyObject {
    func toggleSlot(_ key: UInt8)
    func toggleAccount(_ account: TimerAccount)
    func stop()
    /// +1 or −1: one step (the books' `step` minutes) on the running account.
    func adjust(by direction: Int64)
    func snap()
    func saveNote(_ note: String)
    func searchAccounts(_ query: String) -> [TimerAccount]
    func openInvoicer()
    func openSettings()
    func chooseBooks()
    func setStartAtLogin(_ on: Bool)
    func finishWelcome()
    func panelDidClose()
    /// Whether a screen point is on our status item, whose own action toggles
    /// the panel.
    func isOnStatusItem(_ point: NSPoint) -> Bool
}

/// The panel under the status item: the running line, the slots, the note,
/// the account search, and the welcome and "can't time these books" states.
@MainActor
final class PanelController: NSObject, NSTextFieldDelegate {
    weak var actions: PanelActions?
    /// Shown in the welcome ("⌃⌥⌘T opens this panel…").
    var activationDisplay = KeyCombo.defaultActivation.display

    let panel: KeyablePanel
    var isOpen: Bool { panel.isVisible }

    private enum Mode {
        case list
        case search
    }

    private static let width: CGFloat = 330
    private static let inset: CGFloat = 14

    private let effect = NSVisualEffectView()
    private let keyView = PanelKeyView()
    private let stack = NSStackView()
    private let noteField = NSTextField(string: "")
    private lazy var search: AccountSearchView = {
        let view = AccountSearchView(placeholder: "Search accounts") { [weak self] query in
            self?.actions?.searchAccounts(query) ?? []
        }
        view.onPick = { [weak self] account in self?.actions?.toggleAccount(account) }
        view.onCancel = { [weak self] in self?.leaveSearch() }
        return view
    }()

    private var state: TimerState?
    private var welcome = false
    private var mode = Mode.list
    private var pendingRender = false
    private var noteBeforeEditing = ""
    private var selectable: [(row: ClickableRow, action: () -> Void)] = []
    private var selectedIndex: Int?
    private var outsideClickMonitor: Any?
    /// Inside `close()`: ordering the panel out resigns its key status too.
    private var isClosing = false

    override init() {
        panel = KeyablePanel(
            contentRect: NSRect(x: 0, y: 0, width: Self.width, height: 400),
            styleMask: [.borderless, .nonactivatingPanel],
            backing: .buffered,
            defer: true
        )
        super.init()
        panel.becomesKeyOnlyIfNeeded = false
        panel.isFloatingPanel = true
        panel.level = .popUpMenu
        panel.hidesOnDeactivate = false
        panel.isOpaque = false
        panel.backgroundColor = .clear
        panel.hasShadow = true
        panel.isReleasedWhenClosed = false
        panel.animationBehavior = .none
        panel.collectionBehavior = [.canJoinAllSpaces, .fullScreenAuxiliary, .transient, .ignoresCycle]
        panel.onCancel = { [weak self] in self?.close() }
        panel.onResignKey = { [weak self] in self?.lostKeyboard() }
        keyView.onKey = { [weak self] key in self?.handle(key) ?? false }

        noteField.placeholderString = "Note (n)"
        noteField.delegate = self
        noteField.usesSingleLineMode = true
        noteField.lineBreakMode = .byTruncatingTail
        noteField.cell?.isScrollable = true
        noteField.cell?.wraps = false
        noteField.font = .systemFont(ofSize: 12)
        noteField.controlSize = .small

        effect.material = .popover
        effect.blendingMode = .behindWindow
        effect.state = .active
        effect.maskImage = UI.roundedMask(radius: 12)

        stack.orientation = .vertical
        stack.alignment = .leading
        stack.spacing = 6
        stack.edgeInsets = NSEdgeInsets(top: 12, left: Self.inset, bottom: 10, right: Self.inset)
        stack.translatesAutoresizingMaskIntoConstraints = false
        keyView.translatesAutoresizingMaskIntoConstraints = false
        keyView.addSubview(stack)
        effect.addSubview(keyView)
        NSLayoutConstraint.activate([
            keyView.leadingAnchor.constraint(equalTo: effect.leadingAnchor),
            keyView.trailingAnchor.constraint(equalTo: effect.trailingAnchor),
            keyView.topAnchor.constraint(equalTo: effect.topAnchor),
            keyView.bottomAnchor.constraint(equalTo: effect.bottomAnchor),
            stack.leadingAnchor.constraint(equalTo: keyView.leadingAnchor),
            stack.trailingAnchor.constraint(equalTo: keyView.trailingAnchor),
            stack.topAnchor.constraint(equalTo: keyView.topAnchor),
            stack.bottomAnchor.constraint(equalTo: keyView.bottomAnchor),
            stack.widthAnchor.constraint(equalToConstant: Self.width),
        ])
        panel.contentView = effect
        panel.initialFirstResponder = keyView
    }

    // MARK: Open and close

    /// Opens under the status item (`buttonWindow` is its window), or at the
    /// top right of the screen under the pointer when the item has no place
    /// on screen (hidden by the notch, or in its first second).
    func open(state: TimerState, welcome: Bool, under buttonWindow: NSWindow?) {
        self.state = state
        self.welcome = welcome
        mode = .list
        selectedIndex = nil
        render()
        place(under: buttonWindow)
        panel.makeKeyAndOrderFront(nil)
        panel.makeFirstResponder(keyView)
        outsideClickMonitor = NSEvent.addGlobalMonitorForEvents(
            matching: [.leftMouseDown, .rightMouseDown, .otherMouseDown]
        ) { [weak self] _ in
            MainActor.assumeIsolated {
                guard let self else { return }
                // A click on our own status item arrives here too (its
                // mouse-down) before the button's action (its mouse-up).
                // Closing here would let that action reopen the panel.
                if self.actions?.isOnStatusItem(NSEvent.mouseLocation) == true { return }
                self.close()
            }
        }
    }

    func close() {
        guard panel.isVisible, !isClosing else { return }
        isClosing = true
        defer { isClosing = false }
        endNoteEditing()
        if let monitor = outsideClickMonitor {
            NSEvent.removeMonitor(monitor)
            outsideClickMonitor = nil
        }
        panel.orderOut(nil)
        mode = .list
        if welcome {
            welcome = false
            actions?.finishWelcome()
        }
        actions?.panelDidClose()
    }

    /// Whatever took the keyboard, the panel goes, as Spotlight's does: the
    /// outside-click monitor sees no ⌘Tab, no ⌘Space, no click in a window
    /// of ours. Not while the pointer is on our status item: its click's own
    /// action toggles the panel (see the outside-click monitor).
    private func lostKeyboard() {
        guard panel.isVisible, !isClosing else { return }
        if actions?.isOnStatusItem(NSEvent.mouseLocation) == true { return }
        close()
    }

    /// New state while open: a minute tick, a change from elsewhere, an action.
    func update(state: TimerState) {
        self.state = state
        guard panel.isVisible else { return }
        if mode == .search || noteField.currentEditor() != nil {
            pendingRender = true
            return
        }
        render()
    }

    func openSearch() {
        guard let state, state.problem == nil, state.configured, !welcome else {
            NSSound.beep()
            return
        }
        endNoteEditing() // ⌃⌥⌘0 can come mid-note: keep what was typed
        mode = .search
        render()
        search.reset()
        search.focus()
    }

    /// Leaves the note field, if it is being edited: ending the edit saves
    /// the note. Rendering the panel anew mid-edit would drop it instead.
    private func endNoteEditing() {
        if noteField.currentEditor() != nil {
            panel.makeFirstResponder(keyView)
        }
    }

    private func leaveSearch() {
        mode = .list
        render()
        panel.makeFirstResponder(keyView)
    }

    private func place(under buttonWindow: NSWindow?) {
        let size = panel.frame.size
        if let frame = buttonWindow?.frame, frame.height > 0,
           let screen = buttonWindow?.screen ?? NSScreen.screens.first(where: { $0.frame.intersects(frame) }) {
            let visible = screen.visibleFrame
            let x = min(max(frame.minX, visible.minX + 4), visible.maxX - size.width - 4)
            panel.setFrameOrigin(NSPoint(x: x, y: frame.minY - size.height - 4))
            return
        }
        let mouse = NSEvent.mouseLocation
        guard let screen = NSScreen.screens.first(where: { NSMouseInRect(mouse, $0.frame, false) }) ?? NSScreen.main else { return }
        let visible = screen.visibleFrame
        panel.setFrameOrigin(NSPoint(x: visible.maxX - size.width - 8, y: visible.maxY - size.height - 4))
    }

    /// Fits the panel to its content, keeping its top edge where it was.
    private func fitToContent() {
        effect.layoutSubtreeIfNeeded()
        let size = effect.fittingSize
        var frame = panel.frame
        let top = frame.maxY
        frame.size = size
        frame.origin.y = top - size.height
        if let visible = panel.screen?.visibleFrame, frame.minY < visible.minY + 4 {
            frame.origin.y = visible.minY + 4
        }
        panel.setFrame(frame, display: true)
    }

    // MARK: Keys

    private func handle(_ key: PanelKey) -> Bool {
        if welcome {
            switch key {
            case .confirm, .cancel: close()
            default: NSSound.beep()
            }
            return true
        }
        guard let actions else { return false }
        let running = state?.running != nil
        switch key {
        case let .digit(digit):
            // `0` always picks another account, as in the Invoicer's tracker;
            // a click on slot 0's line toggles what it holds.
            if digit == 0 {
                openSearch()
            } else {
                actions.toggleSlot(digit)
            }
        case .stop: actions.stop()
        case .plus, .minus:
            if running { actions.adjust(by: key == .plus ? 1 : -1) } else { NSSound.beep() }
        case .note:
            if running { panel.makeFirstResponder(noteField) } else { NSSound.beep() }
        case .snap: actions.snap()
        case .search: openSearch()
        case .up: moveSelection(by: -1)
        case .down: moveSelection(by: 1)
        case .confirm:
            if let selectedIndex, selectable.indices.contains(selectedIndex) {
                selectable[selectedIndex].action()
            } else {
                NSSound.beep()
            }
        case .cancel: close()
        }
        return true
    }

    private var slotZeroIsEmpty: Bool {
        state?.slots.first(where: { $0.key == 0 })?.account == nil
    }

    private func moveSelection(by delta: Int) {
        guard !selectable.isEmpty else { return }
        let next = selectedIndex.map { $0 + delta } ?? (delta > 0 ? 0 : selectable.count - 1)
        selectedIndex = min(max(next, 0), selectable.count - 1)
        for (index, entry) in selectable.enumerated() {
            entry.row.isSelected = index == selectedIndex
        }
    }

    // MARK: Content

    private func render() {
        pendingRender = false
        for view in stack.arrangedSubviews {
            stack.removeArrangedSubview(view)
            view.removeFromSuperview()
        }
        selectable = []

        guard let state else { return }
        add(header(state), fullWidth: true, spacingAfter: 8)
        if welcome {
            renderWelcome()
        } else if let message = Self.message(for: state) {
            renderMessage(title: message.title, body: message.body)
        } else if mode == .search {
            add(runningLine(state, clickable: false), fullWidth: true)
            add(UI.separator(), fullWidth: true)
            add(search, fullWidth: true)
            add(UI.label("↑↓ choose · ↩ start or stop · esc back", size: 11, color: .tertiaryLabelColor), fullWidth: false)
        } else {
            renderList(state)
        }
        if let selectedIndex, selectable.indices.contains(selectedIndex) {
            selectable[selectedIndex].row.isSelected = true
        } else {
            selectedIndex = nil
        }
        fitToContent()
    }

    private func add(_ view: NSView, fullWidth: Bool, spacingAfter: CGFloat? = nil) {
        stack.addArrangedSubview(view)
        if fullWidth {
            view.widthAnchor.constraint(equalTo: stack.widthAnchor, constant: -2 * Self.inset).isActive = true
        }
        if let spacingAfter { stack.setCustomSpacing(spacingAfter, after: view) }
    }

    private func header(_ state: TimerState) -> NSView {
        let books = UI.label(state.booksName ?? "Ledgeline Timer", size: 12, weight: .semibold, color: .secondaryLabelColor)
        books.setContentHuggingPriority(.defaultLow, for: .horizontal)
        books.setContentCompressionResistancePriority(.defaultLow, for: .horizontal)
        var views: [NSView] = [books]
        if state.configured, state.problem == nil, !welcome {
            views.append(UI.figure("Today \(Text.minutes(state.todayMinutes))", size: 12, weight: .semibold))
        }
        return UI.row(views)
    }

    private func runningLine(_ state: TimerState, clickable: Bool) -> NSView {
        guard let running = state.running else {
            return UI.label("No active timer", color: .secondaryLabelColor)
        }
        let marker = UI.label("▶", size: 11, color: .controlAccentColor)
        let name = UI.label(running.label, weight: .semibold)
        name.setContentHuggingPriority(.defaultLow, for: .horizontal)
        name.setContentCompressionResistancePriority(.defaultLow, for: .horizontal)
        let since = UI.figure("since \(running.since)", size: 11, color: .tertiaryLabelColor)
        let shown = UI.figure(Text.minutes(running.shownMinutes), size: 13, weight: .semibold, color: .labelColor)
        let line = UI.row([marker, name, since, shown])
        guard clickable else { return line }
        let row = ClickableRow(content: line)
        row.toolTip = "Click or press . to stop"
        let stop: () -> Void = { [weak self] in self?.actions?.stop() }
        row.onClick = stop
        selectable.append((row, stop))
        return row
    }

    private func renderList(_ state: TimerState) {
        add(runningLine(state, clickable: true), fullWidth: true)
        if let running = state.running {
            let step = max(1, state.step)
            let minus = UI.button("−\(step)m", target: self, action: #selector(minusClicked))
            minus.toolTip = "−"
            let plus = UI.button("+\(step)m", target: self, action: #selector(plusClicked))
            plus.toolTip = "+"
            let stop = UI.button("Stop", target: self, action: #selector(stopClicked))
            stop.toolTip = "."
            add(UI.row([minus, plus, stop]), fullWidth: false)
            if noteField.currentEditor() == nil {
                noteField.stringValue = running.note ?? ""
                noteBeforeEditing = noteField.stringValue
            }
            add(noteField, fullWidth: true)
        }
        add(UI.separator(), fullWidth: true)

        for slot in state.slots {
            add(slotRow(slot), fullWidth: true)
        }
        if !slotZeroIsEmpty {
            add(otherRow(), fullWidth: true)
        }

        add(UI.separator(), fullWidth: true)
        add(footer(), fullWidth: true)
        add(UI.label("1–9 start/stop · 0 other · . stop · +/− step · n note · _ snap", size: 10.5, color: .tertiaryLabelColor), fullWidth: true)
    }

    private func slotRow(_ slot: TimerSlot) -> NSView {
        let key = UI.figure(String(slot.key), size: 12, weight: .medium)
        key.widthAnchor.constraint(equalToConstant: 12).isActive = true
        let marker = UI.label(slot.running ? "▶" : "", size: 10, color: .controlAccentColor)
        marker.widthAnchor.constraint(equalToConstant: 12).isActive = true
        let isOther = slot.key == 0 && slot.account == nil
        let text = slot.label ?? (isOther ? "Other…" : "—")
        let name = UI.label(text, color: slot.account == nil && !isOther ? .tertiaryLabelColor : .labelColor)
        name.setContentHuggingPriority(.defaultLow, for: .horizontal)
        name.setContentCompressionResistancePriority(.defaultLow, for: .horizontal)
        var views: [NSView] = [key, marker, name]
        if slot.account != nil {
            views.append(UI.figure(Text.minutes(slot.todayMinutes)))
        }
        let row = ClickableRow(content: UI.row(views))
        let action: () -> Void = if isOther {
            { [weak self] in self?.openSearch() }
        } else {
            { [weak self] in self?.actions?.toggleSlot(slot.key) }
        }
        row.onClick = action
        if slot.account != nil || isOther {
            selectable.append((row, action))
        }
        if slot.kind == .pinned, slot.account != nil {
            row.toolTip = "Pinned to \(slot.key)"
        }
        return row
    }

    private func otherRow() -> NSView {
        let key = UI.figure("/", size: 12, weight: .medium)
        key.widthAnchor.constraint(equalToConstant: 12).isActive = true
        let spacer = UI.label("", size: 10)
        spacer.widthAnchor.constraint(equalToConstant: 12).isActive = true
        let name = UI.label("Other…", color: .secondaryLabelColor)
        name.setContentHuggingPriority(.defaultLow, for: .horizontal)
        let row = ClickableRow(content: UI.row([key, spacer, name]))
        let action: () -> Void = { [weak self] in self?.openSearch() }
        row.onClick = action
        selectable.append((row, action))
        return row
    }

    private func footer() -> NSView {
        let invoicer = UI.link("Open Invoicer", target: self, action: #selector(openInvoicerClicked))
        let spacer = NSView()
        spacer.setContentHuggingPriority(.init(1), for: .horizontal)
        let settings = UI.link("Settings…", target: self, action: #selector(settingsClicked))
        settings.toolTip = "⌘,"
        return UI.row([invoicer, spacer, settings])
    }

    private func renderWelcome() {
        add(UI.label("The timer lives in your menu bar", size: 14, weight: .semibold), fullWidth: true, spacingAfter: 8)
        add(UI.wrapping(
            "\(activationDisplay) opens this panel from any app. Press a slot's number to start it, and press it again to stop. Esc closes the panel.",
            size: 12, color: .labelColor
        ), fullWidth: true, spacingAfter: 10)

        let login = NSButton(checkboxWithTitle: "Start at login", target: self, action: #selector(welcomeLoginToggled(_:)))
        let loginState = LoginItem.state
        login.state = loginState == .on || loginState == .needsApproval ? .on : .off
        login.isEnabled = loginState != .unavailable
        add(login, fullWidth: false)
        let explanation = LoginItem.explanation
        if !explanation.isEmpty {
            add(UI.wrapping(explanation, size: 11), fullWidth: true)
        }
        if loginState == .needsApproval {
            add(UI.button("Open Login Items…", target: self, action: #selector(openLoginItemsClicked)), fullWidth: false)
        }

        let done = UI.button("Done", target: self, action: #selector(doneClicked), small: false)
        done.keyEquivalent = "\r"
        let spacer = NSView()
        spacer.setContentHuggingPriority(.init(1), for: .horizontal)
        add(UI.row([spacer, done]), fullWidth: true)
    }

    private func renderMessage(title: String, body: String) {
        add(UI.label(title, size: 13, weight: .semibold), fullWidth: true, spacingAfter: 4)
        add(UI.wrapping(body, size: 12), fullWidth: true, spacingAfter: 10)
        let choose = UI.button("Choose books…", target: self, action: #selector(chooseBooksClicked), small: false)
        let invoicer = UI.button("Open Invoicer", target: self, action: #selector(openInvoicerClicked), small: false)
        add(UI.row([choose, invoicer]), fullWidth: false)
        add(UI.separator(), fullWidth: true)
        let spacer = NSView()
        spacer.setContentHuggingPriority(.init(1), for: .horizontal)
        add(UI.row([spacer, UI.link("Settings…", target: self, action: #selector(settingsClicked))]), fullWidth: true)
    }

    /// Why these books can't be timed, if they can't.
    private static func message(for state: TimerState) -> (title: String, body: String)? {
        if state.books == nil {
            return ("No books chosen", "Choose the books' main journal, or open the menu bar timer from the Invoicer (Settings → Appearance → Time tracker) to time the books it has open.")
        }
        if let problem = state.problem {
            return ("These books can't be used", problem)
        }
        if !state.configured {
            return ("Time tracking isn't set up", "Set up time tracking in the Invoicer, then come back here.")
        }
        return nil
    }

    // MARK: Buttons

    @objc private func minusClicked() { actions?.adjust(by: -1) }
    @objc private func plusClicked() { actions?.adjust(by: 1) }
    @objc private func stopClicked() { actions?.stop() }
    @objc private func openInvoicerClicked() { actions?.openInvoicer() }
    @objc private func settingsClicked() { actions?.openSettings() }
    @objc private func chooseBooksClicked() { actions?.chooseBooks() }
    @objc private func openLoginItemsClicked() { LoginItem.openSystemSettings() }
    @objc private func doneClicked() { close() }

    @objc private func welcomeLoginToggled(_ sender: NSButton) {
        actions?.setStartAtLogin(sender.state == .on)
        render() // the explanation and approval button follow the new status
    }

    // MARK: The note field

    func controlTextDidEndEditing(_ obj: Notification) {
        let note = noteField.stringValue
        if note != noteBeforeEditing {
            noteBeforeEditing = note
            actions?.saveNote(note)
        }
        if pendingRender { render() }
    }

    /// Return saves and goes back to the slot keys; Esc puts the note back.
    func control(_ control: NSControl, textView: NSTextView, doCommandBy commandSelector: Selector) -> Bool {
        switch commandSelector {
        case #selector(NSResponder.insertNewline(_:)):
            panel.makeFirstResponder(keyView)
            return true
        case #selector(NSResponder.cancelOperation(_:)):
            noteField.stringValue = noteBeforeEditing
            panel.makeFirstResponder(keyView)
            return true
        default:
            return false
        }
    }
}
