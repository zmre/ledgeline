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
    /// Moves the running account's start by `minutes` (one step, ±).
    func adjust(minutes: Int64)
    func snap()
    /// Saves the note of `account`'s running entry. Throws the core's
    /// refusal (a `tag:` hledger would read, with a suggestion; `account` no
    /// longer running), for the panel to show.
    func saveNote(_ note: String, for account: String) throws
    /// A message that has to be read where the panel can't show it: a long
    /// toast.
    func showError(_ message: String)
    func searchAccounts(_ query: String) -> [TimerAccount]
    func openInvoicer()
    func openSettings()
    /// Quits the Timer, as the right-click menu's Quit does.
    func quit()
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

    /// What the content is built from, with the figures left out (see
    /// `render`).
    private struct Layout: Equatable {
        var state: TimerState
        var welcome: Bool
        var mode: Mode
        var activationDisplay: String
        var noteRefusal: NoteRefusal?
    }

    /// A note the core refused, and the account it was for. The typed text
    /// stays in the field and the message under it until the note is saved,
    /// put back (Esc), or that account no longer runs.
    private struct NoteRefusal: Equatable {
        var message: String
        var account: String?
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
    /// The layout of what is drawn; nil before the first build.
    private var drawnLayout: Layout?
    /// The figures drawn, each with how it reads from a state.
    private var figures: [(label: NSTextField, text: (TimerState) -> String)] = []
    /// The saved note: what Esc puts back, and what a changed note is told
    /// from. A refused note leaves it as it was.
    private var noteBeforeEditing = ""
    private var noteRefusal: NoteRefusal?
    /// The account the note being typed is for: the one running when the
    /// field was entered, or when typing began after a click into it (a
    /// refused note keeps its own). The core refuses a note for an account
    /// no longer running, so a switch elsewhere mid-note can't land it on
    /// the new timer.
    private var noteAccount: String?
    /// While a note is saved: the refresh the save makes leaves the field's
    /// text alone.
    private var isSavingNote = false
    private var selectable: [(row: ClickableRow, action: () -> Void)] = []
    private var selectedIndex: Int?
    private var outsideClickMonitor: Any?
    private lazy var login: LoginItemControls = {
        let controls = LoginItemControls()
        controls.onToggle = { [weak self] on in
            self?.actions?.setStartAtLogin(on)
            self?.render(anew: true) // the line and the approval button follow the new status
        }
        return controls
    }()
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
        render(anew: true) // last time's hover and selection are stale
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
    /// Mid-search or mid-note only the figures change; anything more waits
    /// for the field to be left (building anew would take the field away).
    func update(state: TimerState) {
        self.state = state
        guard panel.isVisible else { return }
        if mode == .search || noteField.currentEditor() != nil, layout(of: state) != drawnLayout {
            pendingRender = true
            return
        }
        render()
    }

    /// Other…: the search over every account. With nothing typed the core
    /// lists slot 0's account first, and the search selects its first line.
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
            // `0` always picks another account, as in the Invoicer's tracker
            // (and as a click on slot 0's line does).
            if digit == 0 {
                openSearch()
            } else {
                actions.toggleSlot(digit)
            }
        case .stop: actions.stop()
        case .plus, .minus:
            step(key == .plus ? 1 : -1)
        case .note:
            if running {
                noteAccount = noteRefusal?.account ?? state?.running?.account
                panel.makeFirstResponder(noteField)
            } else {
                NSSound.beep()
            }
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

    private func moveSelection(by delta: Int) {
        guard !selectable.isEmpty else { return }
        let next = selectedIndex.map { $0 + delta } ?? (delta > 0 ? 0 : selectable.count - 1)
        selectedIndex = min(max(next, 0), selectable.count - 1)
        for (index, entry) in selectable.enumerated() {
            entry.row.isSelected = index == selectedIndex
        }
    }

    // MARK: Content

    /// Draws the state. Only the figures change when nothing else did (the
    /// minute tick, a step): set in place, a row under a still pointer keeps
    /// its highlight, which a new row only gets once the pointer moves.
    /// Anything else builds the content anew, as does `anew`.
    private func render(anew: Bool = false) {
        pendingRender = false
        guard let state else { return }
        if let refusal = noteRefusal, refusal.account != state.running?.account {
            noteRefusal = nil // its timer has stopped or switched
        }
        let layout = layout(of: state)
        if !anew, layout == drawnLayout {
            for figure in figures {
                let text = figure.text(state)
                if figure.label.stringValue != text { figure.label.stringValue = text }
            }
            return
        }
        build(state)
        drawnLayout = layout
    }

    /// `state` with every figure the content shows blanked, and what else it
    /// is built from. Whatever ticks must be blanked here (and drawn with
    /// `figure`), or each tick builds the content anew.
    private func layout(of state: TimerState) -> Layout {
        var bare = state
        bare.todayMinutes = 0
        bare.todayText = ""
        bare.title = nil
        bare.refreshInSeconds = nil
        bare.running?.since = ""
        bare.running?.shownMinutes = 0
        bare.running?.shownText = ""
        bare.running?.sessionMinutes = 0
        for index in bare.slots.indices {
            bare.slots[index].todayMinutes = 0
            bare.slots[index].todayText = ""
        }
        return Layout(state: bare, welcome: welcome, mode: mode, activationDisplay: activationDisplay, noteRefusal: noteRefusal)
    }

    /// A figure that follows the state in place (see `render`).
    private func figure(size: CGFloat = 12, weight: NSFont.Weight = .regular, color: NSColor = .secondaryLabelColor,
                        _ text: @escaping (TimerState) -> String) -> NSTextField {
        let label = UI.figure(state.map(text) ?? "", size: size, weight: weight, color: color)
        figures.append((label, text))
        return label
    }

    private func build(_ state: TimerState) {
        for view in stack.arrangedSubviews {
            stack.removeArrangedSubview(view)
            view.removeFromSuperview()
        }
        selectable = []
        figures = []

        add(header(state), fullWidth: true, spacingAfter: 8)
        if welcome {
            renderWelcome()
        } else if let trouble = BooksTrouble(state) {
            renderMessage(title: trouble.title, body: trouble.detail)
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
            views.append(figure(size: 12, weight: .semibold) { "Today \($0.todayText)" })
        }
        return UI.row(views)
    }

    private func runningLine(_ state: TimerState, clickable: Bool) -> NSView {
        guard let running = state.running else {
            return UI.label(Text.noActiveTimer, color: .secondaryLabelColor)
        }
        let marker = UI.label("▶", size: 11, color: .controlAccentColor)
        let name = UI.label(running.label, weight: .semibold)
        name.setContentHuggingPriority(.defaultLow, for: .horizontal)
        name.setContentCompressionResistancePriority(.defaultLow, for: .horizontal)
        let since = figure(size: 11, color: .tertiaryLabelColor) { "since \($0.running?.since ?? "")" }
        let shown = figure(size: 13, weight: .semibold, color: .labelColor) { $0.running?.shownText ?? "" }
        let line = UI.row([marker, name, since, shown])
        guard clickable else { return line }
        let row = clickableRow(line) { [weak self] in self?.actions?.stop() }
        row.toolTip = "Click or press . to stop"
        return row
    }

    private func renderList(_ state: TimerState) {
        add(runningLine(state, clickable: true), fullWidth: true)
        if let running = state.running {
            let step = Self.stepMinutes(state)
            let minus = UI.button("−\(step)m", target: self, action: #selector(minusClicked))
            minus.toolTip = "−"
            let plus = UI.button("+\(step)m", target: self, action: #selector(plusClicked))
            plus.toolTip = "+"
            let stop = UI.button("Stop", target: self, action: #selector(stopClicked))
            stop.toolTip = "."
            add(UI.row([minus, plus, stop]), fullWidth: false)
            showNote(of: running)
            add(noteField, fullWidth: true)
            if let noteRefusal {
                add(UI.wrapping(noteRefusal.message, size: 11, color: .systemRed), fullWidth: true)
            }
        }
        add(UI.separator(), fullWidth: true)

        for slot in state.slots {
            add(slotRow(slot), fullWidth: true)
        }

        add(UI.label("1–9 start/stop · 0 other · . stop · +/− step · n note · _ snap back", size: 10.5, color: .tertiaryLabelColor), fullWidth: true)
        addFooter()
    }

    /// A slot's line: a click toggles it, as its key does. Slot 0's always
    /// reads Other… and opens the search, by click and by key, as `0` does
    /// (`/` too). The account it remembers, the last picked there, shows
    /// beside it with its figure and ▶, and the search lists it first,
    /// selected, so Return there toggles it.
    private func slotRow(_ slot: TimerSlot) -> NSView {
        let key = slot.key
        let today = slot.account == nil ? [] : [figure { state in
            state.slots.first { $0.key == key }?.todayText ?? ""
        }]
        if key == 0 {
            let remembered = slot.account.map { UI.label(slot.label ?? $0, size: 12, color: .secondaryLabelColor) }
            let line = Self.listLine(key: "0", running: slot.running, name: UI.label("Other…"), detail: remembered, then: today)
            let row = clickableRow(line) { [weak self] in self?.openSearch() }
            row.toolTip = "Search all accounts"
            return row
        }
        let name = UI.label(slot.label ?? "—", color: slot.account == nil ? .tertiaryLabelColor : .labelColor)
        let line = Self.listLine(key: String(key), running: slot.running, name: name, then: today)
        let row = clickableRow(line, byKeys: slot.account != nil) { [weak self] in self?.actions?.toggleSlot(key) }
        if slot.kind == .pinned, slot.account != nil {
            row.toolTip = "Pinned to \(key)"
        }
        return row
    }

    /// A line of the slot list: its key, ▶ while it runs, the name, a
    /// secondary detail where there is one, and what follows (its figure).
    /// The detail, else the name, takes the room and is cut short first.
    private static func listLine(key: String, running: Bool, name: NSTextField, detail: NSTextField? = nil,
                                 then trailing: [NSView] = []) -> NSView {
        let keyLabel = UI.figure(key, size: 12, weight: .medium)
        keyLabel.widthAnchor.constraint(equalToConstant: 12).isActive = true
        let marker = UI.label(running ? "▶" : "", size: 10, color: .controlAccentColor)
        marker.widthAnchor.constraint(equalToConstant: 12).isActive = true
        if detail != nil {
            name.setContentHuggingPriority(.defaultHigh, for: .horizontal)
            name.setContentCompressionResistancePriority(.defaultHigh, for: .horizontal)
        }
        let roomy = detail ?? name
        roomy.setContentHuggingPriority(.defaultLow, for: .horizontal)
        roomy.setContentCompressionResistancePriority(.defaultLow, for: .horizontal)
        return UI.row([keyLabel, marker, name] + (detail.map { [$0] } ?? []) + trailing)
    }

    /// A line that acts on a click; `byKeys` ones the arrow keys and Return
    /// reach too.
    private func clickableRow(_ content: NSView, byKeys: Bool = true, action: @escaping () -> Void) -> ClickableRow {
        let row = ClickableRow(content: content)
        row.onClick = action
        if byKeys { selectable.append((row, action)) }
        return row
    }

    /// The panel's foot in the slot list and the "can't time these books"
    /// message: menu-like lines, as the menu bar's own panels end. Out of the
    /// arrow keys' reach (they move through the slots); ⌘, still opens
    /// Settings. Quit shows no key: there is no ⌘Q (see `installMainMenu`).
    private func addFooter() {
        add(UI.separator(), fullWidth: true)
        add(UI.menuItem("Open Invoicer") { [weak self] in self?.actions?.openInvoicer() }, fullWidth: true)
        add(UI.menuItem("Settings…", shortcut: "⌘,") { [weak self] in self?.actions?.openSettings() }, fullWidth: true)
        add(UI.menuItem("Quit Ledgeline Timer") { [weak self] in self?.actions?.quit() }, fullWidth: true)
    }

    private func renderWelcome() {
        add(UI.label("The timer lives in your menu bar", size: 14, weight: .semibold), fullWidth: true, spacingAfter: 8)
        add(UI.wrapping(
            "\(activationDisplay) opens this panel from any app. Press a slot's number to start it, and press it again to stop. Esc closes the panel.",
            size: 12, color: .labelColor
        ), fullWidth: true, spacingAfter: 10)

        login.update()
        add(login.checkbox, fullWidth: false)
        // Only what shows: a hidden view in the stack would still take its spacing.
        if !login.explanation.isHidden { add(login.explanation, fullWidth: true) }
        if !login.approve.isHidden { add(login.approve, fullWidth: false) }

        let done = UI.button("Done", target: self, action: #selector(doneClicked), small: false)
        done.keyEquivalent = "\r"
        add(UI.row([UI.spacer(), done]), fullWidth: true)
    }

    private func renderMessage(title: String, body: String) {
        add(UI.label(title, size: 13, weight: .semibold), fullWidth: true, spacingAfter: 4)
        add(UI.wrapping(body, size: 12), fullWidth: true, spacingAfter: 10)
        add(UI.button("Choose books…", target: self, action: #selector(chooseBooksClicked), small: false), fullWidth: false)
        addFooter()
    }

    // MARK: Buttons

    @objc private func minusClicked() { step(-1) }
    @objc private func plusClicked() { step(1) }

    /// One `+`/`−` step (`direction` ±1) on the running account, of the
    /// minutes the buttons show.
    private func step(_ direction: Int64) {
        guard let state, state.running != nil else {
            NSSound.beep()
            return
        }
        actions?.adjust(minutes: direction * Self.stepMinutes(state))
    }

    /// The books' `step`, at least a minute.
    private static func stepMinutes(_ state: TimerState) -> Int64 {
        max(1, state.step)
    }
    @objc private func stopClicked() { actions?.stop() }
    @objc private func chooseBooksClicked() { actions?.chooseBooks() }
    @objc private func doneClicked() { close() }

    // MARK: The note field

    func controlTextDidBeginEditing(_ obj: Notification) {
        if noteAccount == nil { noteAccount = state?.running?.account } // entered by a click
    }

    func controlTextDidEndEditing(_ obj: Notification) {
        let note = noteField.stringValue
        let account = noteAccount ?? noteRefusal?.account ?? state?.running?.account
        noteAccount = nil
        if note != noteBeforeEditing { save(note: note, for: account) }
        render() // what waited for the field; a refusal's message, or its end
    }

    /// The running entry's note in the field, as saved; not while the field
    /// is edited, saved, or holds a refused note to fix.
    private func showNote(of running: TimerRunning) {
        guard noteField.currentEditor() == nil, !isSavingNote, noteRefusal == nil else { return }
        noteField.stringValue = running.note ?? ""
        noteBeforeEditing = noteField.stringValue
    }

    /// Saves a changed note. Refused, it stays to be fixed: the typed text in
    /// the field, the core's message under it, the field edited again.
    /// With the panel closing, or the timer it was for gone, the message goes
    /// to a long toast as well; the typed note waits for the panel's next
    /// opening while its timer runs.
    private func save(note: String, for account: String?) {
        guard let actions else { return }
        isSavingNote = true
        var refusal: String?
        if let account {
            do {
                try actions.saveNote(note, for: account)
            } catch {
                refusal = error.timerMessage
            }
        } else {
            refusal = Text.noActiveTimer // nothing ran when typing began, nor runs now
        }
        isSavingNote = false
        guard let refusal else {
            noteRefusal = nil
            noteBeforeEditing = note
            if let running = state?.running { showNote(of: running) } // as the core wrote it
            return
        }
        noteRefusal = NoteRefusal(message: refusal, account: account)
        if isClosing || state?.running?.account != account {
            actions.showError("Note not saved: \(refusal)")
        } else {
            Task { @MainActor [weak self] in self?.editNoteAgain() }
        }
    }

    /// Back into the note field after a refusal, the cursor after the text.
    private func editNoteAgain() {
        guard panel.isVisible, !isClosing, mode == .list, !welcome, noteRefusal != nil,
              noteField.window === panel, noteField.currentEditor() == nil
        else { return }
        noteAccount = noteRefusal?.account
        panel.makeFirstResponder(noteField)
        noteField.currentEditor()?.selectedRange = NSRange(location: noteField.stringValue.utf16.count, length: 0)
    }

    /// Return saves and goes back to the slot keys; Esc puts the note back.
    func control(_ control: NSControl, textView: NSTextView, doCommandBy commandSelector: Selector) -> Bool {
        switch commandSelector {
        case #selector(NSResponder.insertNewline(_:)):
            panel.makeFirstResponder(keyView)
            return true
        case #selector(NSResponder.cancelOperation(_:)):
            noteField.stringValue = noteBeforeEditing
            noteRefusal = nil
            panel.makeFirstResponder(keyView)
            return true
        default:
            return false
        }
    }
}
