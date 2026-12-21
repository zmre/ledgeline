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
        onListening?(true)
        monitor = NSEvent.addLocalMonitorForEvents(matching: [.keyDown]) { [weak self] event in
            let recorded = MainActor.assumeIsolated { self?.record(event) ?? false }
            return recorded ? nil : event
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
        cancel()
        combo = recorded
        onRecord?(recorded)
        return true
    }

    private func updateTitle() {
        title = isListening ? "Type the new key…" : combo.display
    }
}
