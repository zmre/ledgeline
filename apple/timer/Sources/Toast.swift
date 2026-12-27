import AppKit

/// A small dark box just under the menu bar for about 1.5 s, then a fade.
/// Clicks pass through it, it shows on every Space and over full-screen apps,
/// and it needs no notification permission. A new toast replaces the last.
@MainActor
final class Toast {
    private let panel: NSPanel
    private let label = NSTextField(wrappingLabelWithString: "")
    private var generation = 0

    /// How long a message that has to be read stays (an error, a refused
    /// note); a confirmation stays 1.5 s.
    static let long: Duration = .seconds(5)
    /// The widest line of text; a longer message wraps rather than lose its
    /// middle (a refusal's reason, a path).
    private static let textWidth: CGFloat = 520

    init() {
        panel = NSPanel(
            contentRect: NSRect(x: 0, y: 0, width: 200, height: 44),
            styleMask: [.borderless, .nonactivatingPanel],
            backing: .buffered,
            defer: true
        )
        panel.level = .statusBar
        panel.ignoresMouseEvents = true
        panel.isOpaque = false
        panel.backgroundColor = .clear
        panel.hasShadow = false
        panel.hidesOnDeactivate = false
        panel.isReleasedWhenClosed = false
        panel.animationBehavior = .none
        panel.collectionBehavior = [.canJoinAllSpaces, .fullScreenAuxiliary, .stationary, .ignoresCycle]

        let background = NSView()
        background.wantsLayer = true
        background.layer?.backgroundColor = NSColor(white: 0.08, alpha: 0.88).cgColor
        background.layer?.cornerRadius = 12
        background.layer?.cornerCurve = .continuous

        label.font = .systemFont(ofSize: 15, weight: .semibold)
        label.textColor = .white
        label.alignment = .center
        label.lineBreakMode = .byWordWrapping
        background.addSubview(label)
        panel.contentView = background
    }

    /// Shows `text` centred under the menu bar of `screen` (the status item's),
    /// else of the screen under the pointer, for `duration` before it fades.
    func show(_ text: String, on screen: NSScreen?, for duration: Duration = .milliseconds(1500)) {
        guard !text.isEmpty else { return }
        // VoiceOver doesn't read a panel that never takes the focus.
        NSAccessibility.post(element: NSApp as Any, notification: .announcementRequested, userInfo: [
            .announcement: text,
            .priority: NSAccessibilityPriorityLevel.high.rawValue,
        ])
        let mouse = NSEvent.mouseLocation
        guard let target = screen
            ?? NSScreen.screens.first(where: { NSMouseInRect(mouse, $0.frame, false) })
            ?? NSScreen.main
        else { return }

        label.stringValue = text
        let visible = target.visibleFrame
        let bounds = NSRect(x: 0, y: 0, width: min(Self.textWidth, visible.width - 76), height: visible.height / 2)
        let textSize = label.cell?.cellSize(forBounds: bounds) ?? label.intrinsicContentSize
        let size = NSSize(width: ceil(textSize.width) + 36, height: ceil(textSize.height) + 20)
        let origin = NSPoint(x: round(target.frame.midX - size.width / 2), y: round(visible.maxY - size.height - 10))
        panel.setFrame(NSRect(origin: origin, size: size), display: false)
        label.frame = NSRect(x: 18, y: 10, width: size.width - 36, height: ceil(textSize.height))

        generation += 1
        let thisToast = generation
        panel.alphaValue = 1
        panel.orderFrontRegardless()
        Task { @MainActor [weak self] in
            try? await Task.sleep(for: duration)
            self?.fadeOut(thisToast)
        }
    }

    private func fadeOut(_ toast: Int) {
        guard toast == generation else { return }
        NSAnimationContext.runAnimationGroup({ context in
            context.duration = 0.4
            panel.animator().alphaValue = 0
        }, completionHandler: { [weak self] in
            MainActor.assumeIsolated {
                guard let self, toast == self.generation else { return }
                self.panel.orderOut(nil)
            }
        })
    }
}
