import Carbon.HIToolbox

/// Global keys through Carbon's `RegisterEventHotKey`: no permission prompt,
/// and the keystroke never reaches the app in front.
@MainActor
final class HotKeys {
    enum Action: Equatable {
        /// The activation key: opens (or closes) the panel.
        case activate
        /// ⌃⌥⌘ and a digit: toggles that slot.
        case slot(UInt8)
        /// ⌃⌥⌘.: stops.
        case stop
    }

    var onAction: ((Action) -> Void)?

    private var registered: [EventHotKeyRef] = []
    private var actions: [UInt32: Action] = [:]
    private var handler: EventHandlerRef?
    private static let signature = OSType(0x4C4C_544D) // 'LLTM'

    /// Replaces every registration. Returns a line per key that couldn't be
    /// registered (another app holds it exclusively), for Settings to show.
    @discardableResult
    func register(activation: KeyCombo?, directKeys: Bool) -> [String] {
        unregisterAll()
        installHandlerIfNeeded()
        var wanted: [(KeyCombo, Action)] = []
        if let activation { wanted.append((activation, .activate)) }
        if directKeys {
            let digits = [kVK_ANSI_0, kVK_ANSI_1, kVK_ANSI_2, kVK_ANSI_3, kVK_ANSI_4,
                          kVK_ANSI_5, kVK_ANSI_6, kVK_ANSI_7, kVK_ANSI_8, kVK_ANSI_9]
            for (slot, code) in digits.enumerated() {
                wanted.append((.hyper(code), .slot(UInt8(slot))))
            }
            wanted.append((.hyper(kVK_ANSI_Period), .stop))
        }

        var failures: [String] = []
        for (index, (combo, action)) in wanted.enumerated() {
            // The activation key wins a clash with a direct key (it was set on purpose).
            if action != .activate, combo == activation { continue }
            let id = UInt32(index + 1)
            var ref: EventHotKeyRef?
            let status = RegisterEventHotKey(
                combo.keyCode, combo.carbonModifiers,
                EventHotKeyID(signature: Self.signature, id: id),
                GetEventDispatcherTarget(), 0, &ref
            )
            if status == noErr, let ref {
                registered.append(ref)
                actions[id] = action
            } else {
                let reason = status == OSStatus(eventHotKeyExistsErr) ? "already taken" : "error \(status)"
                failures.append("\(combo.display): \(reason)")
                Log.app.error("hotkey \(combo.text, privacy: .public) not registered: \(reason, privacy: .public)")
            }
        }
        return failures
    }

    /// While the key recorder listens, so pressing the current key records it
    /// rather than opening the panel.
    func unregisterAll() {
        for ref in registered {
            UnregisterEventHotKey(ref)
        }
        registered.removeAll()
        actions.removeAll()
    }

    private func installHandlerIfNeeded() {
        guard handler == nil else { return }
        var spec = EventTypeSpec(eventClass: OSType(kEventClassKeyboard), eventKind: UInt32(kEventHotKeyPressed))
        let status = InstallEventHandler(GetEventDispatcherTarget(), { _, event, userData in
            guard let event, let userData else { return OSStatus(eventNotHandledErr) }
            var pressed = EventHotKeyID()
            let status = GetEventParameter(
                event, EventParamName(kEventParamDirectObject), EventParamType(typeEventHotKeyID),
                nil, MemoryLayout<EventHotKeyID>.size, nil, &pressed
            )
            guard status == noErr, pressed.signature == HotKeys.signature else { return OSStatus(eventNotHandledErr) }
            let hotKeys = Unmanaged<HotKeys>.fromOpaque(userData).takeUnretainedValue()
            // Carbon delivers hotkey events on the main thread's event loop.
            MainActor.assumeIsolated { hotKeys.fire(pressed.id) }
            return noErr
        }, 1, &spec, Unmanaged.passUnretained(self).toOpaque(), &handler)
        if status != noErr {
            Log.app.error("InstallEventHandler failed: \(status)")
        }
    }

    private func fire(_ id: UInt32) {
        guard let action = actions[id] else { return }
        onAction?(action)
    }
}
