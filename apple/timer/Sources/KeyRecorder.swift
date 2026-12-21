import AppKit

/// The activation key's recorder: click it, then press the new combination.
/// Esc cancels. A key without ctrl, alt or cmd is refused (it would take an
/// ordinary character from every app).
@MainActor
final class KeyRecorder: NSButton {
    var combo = KeyCombo.defaultActivation {
        didSet { updateTitle() }
    }

    /// Called with the new combination when one is recorded.
    var onRecord: ((KeyCombo) -> Void)?
    /// Called with true when listening starts, false when it ends: the global
    /// keys are off meanwhile, so pressing the current key records it.
    var onListening: ((Bool) -> Void)?

    private var monitor: Any?
    /// Listening ends when the window loses the keyboard or the app stops
    /// being the active one: the keys would stay off while you work elsewhere.
    private var observers: [any NSObjectProtocol] = []
    private var isListening: Bool { monitor != nil }

    init() {
        super.init(frame: .zero)
        bezelStyle = .push
        setButtonType(.momentaryPushIn)
        target = self
        action = #selector(clicked)
        font = .monospacedDigitSystemFont(ofSize: NSFont.systemFontSize, weight: .regular)
        widthAnchor.constraint(greaterThanOrEqualToConstant: 150).isActive = true
        updateTitle()
    }

    @available(*, unavailable)
    required init?(coder: NSCoder) { fatalError("not used") }

    func cancel() {
        guard let monitor else { return }
        NSEvent.removeMonitor(monitor)
        self.monitor = nil
        for observer in observers {
            NotificationCenter.default.removeObserver(observer)
        }
        observers.removeAll()
        updateTitle()
        onListening?(false)
    }

    override func viewWillMove(toWindow newWindow: NSWindow?) {
        if newWindow == nil { cancel() }
        super.viewWillMove(toWindow: newWindow)
    }

    @objc private func clicked() {
        if isListening {
            cancel()
            return
        }
        guard let window else { return }
        onListening?(true)
        monitor = NSEvent.addLocalMonitorForEvents(matching: [.keyDown]) { [weak self] event in
            let recorded = MainActor.assumeIsolated { self?.record(event) ?? false }
            return recorded ? nil : event
        }
        let center = NotificationCenter.default
        let ends: [(Notification.Name, AnyObject)] = [
            (NSWindow.didResignKeyNotification, window),
            (NSApplication.didResignActiveNotification, NSApp),
        ]
        for (name, object) in ends {
            observers.append(center.addObserver(forName: name, object: object, queue: .main) { [weak self] _ in
                MainActor.assumeIsolated { self?.cancel() }
            })
        }
        updateTitle()
    }

    /// True when the event was ours (recorded, refused or cancelled).
    private func record(_ event: NSEvent) -> Bool {
        guard event.window == window else {
            cancel()
            return false
        }
        let bare = event.modifierFlags.intersection([.control, .option, .command, .shift]).isEmpty
        if bare, event.keyCode == 53 { // Esc
            cancel()
            return true
        }
        guard let recorded = KeyCombo(event: event) else {
            NSSound.beep()
            return true
        }
        // Saved while the keys are still off, then they come back: registered
        // once, with the new key.
        combo = recorded
        onRecord?(recorded)
        cancel()
        return true
    }

    private func updateTitle() {
        title = isListening ? "Type the new key…" : combo.display
    }
}
