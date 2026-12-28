import AppKit

/// A borderless, NON-ACTIVATING panel that can still become key: it takes the
/// keystrokes while the app you were in stays frontmost (its menus, its
/// window's focus), the technique Spotlight-style launchers use.
/// `.nonactivatingPanel` has to be in the init style mask; set later, it
/// doesn't take.
final class KeyablePanel: NSPanel {
    var onCancel: (() -> Void)?
    /// Something else took the keyboard: another app (⌘Tab), Spotlight
    /// (⌘Space), another window of ours.
    var onResignKey: (() -> Void)?

    override var canBecomeKey: Bool { true }
    override var canBecomeMain: Bool { false }

    override func resignKey() {
        super.resignKey()
        onResignKey?()
    }

    /// Esc from anywhere in the panel that doesn't handle it itself.
    override func cancelOperation(_ sender: Any?) {
        onCancel?()
    }
}

/// A key the panel acts on, as typed in its slot list.
enum PanelKey: Equatable {
    case digit(UInt8)
    case stop
    case plus
    case minus
    case note
    case snap
    case search
    case up
    case down
    case confirm
    case cancel
}

/// The panel's first responder whenever no text field is being edited: turns
/// keystrokes into `PanelKey`s. Command-key combinations go on to the
/// (hidden) main menu, which is what gives ⌘, and the Edit commands.
final class PanelKeyView: NSView {
    var onKey: ((PanelKey) -> Bool)?

    override var acceptsFirstResponder: Bool { true }

    override func keyDown(with event: NSEvent) {
        if let key = Self.key(for: event), onKey?(key) == true { return }
        // Anything else: the standard bindings, which usually beep.
        interpretKeyEvents([event])
    }

    override func cancelOperation(_ sender: Any?) {
        if onKey?(.cancel) != true { window?.cancelOperation(sender) }
    }

    /// Clicking the panel's background leaves any text field, so the keys
    /// work again.
    override func mouseDown(with event: NSEvent) {
        window?.makeFirstResponder(self)
    }

    private static func key(for event: NSEvent) -> PanelKey? {
        let modifiers = event.modifierFlags.intersection(.deviceIndependentFlagsMask)
            .subtracting([.shift, .numericPad, .function, .capsLock])
        guard modifiers.isEmpty else { return nil }
        switch Int(event.keyCode) {
        case 53: return .cancel // Esc
        case 36, 76: return .confirm // Return, keypad Enter
        case 126: return .up
        case 125: return .down
        default: break
        }
        guard let character = event.characters?.first else { return nil }
        if let digit = character.wholeNumberValue, (0...9).contains(digit), character.isASCII {
            return .digit(UInt8(digit))
        }
        let keypad = event.modifierFlags.contains(.numericPad)
        return switch character {
        case ".": .stop
        case "," where keypad: .stop // the keypad's decimal key in some layouts
        case "+", "=": .plus
        case "-", "−": .minus
        case "n", "N": .note
        case "_": .snap
        case "/": .search
        case "j": .down
        case "k": .up
        default: nil
        }
    }
}

/// A clickable line: highlights under the pointer like a menu item and acts
/// on release inside it, as a button does. It can also be "selected" (the
/// keyboard's highlight, from the arrow keys). The highlight reaches 6 pt past
/// the content on each side so the text stays aligned with plain rows.
final class ClickableRow: NSView {
    var onClick: (() -> Void)?
    var isSelected = false {
        didSet { updateHighlight() }
    }

    private let highlight = NSView()
    private var isHovered = false

    init(content: NSView) {
        super.init(frame: .zero)
        wantsLayer = true
        clipsToBounds = false
        highlight.wantsLayer = true
        highlight.layer?.cornerRadius = 5
        highlight.isHidden = true
        for view in [highlight, content] {
            view.translatesAutoresizingMaskIntoConstraints = false
            addSubview(view)
        }
        NSLayoutConstraint.activate([
            highlight.leadingAnchor.constraint(equalTo: leadingAnchor, constant: -6),
            highlight.trailingAnchor.constraint(equalTo: trailingAnchor, constant: 6),
            highlight.topAnchor.constraint(equalTo: topAnchor),
            highlight.bottomAnchor.constraint(equalTo: bottomAnchor),
            content.leadingAnchor.constraint(equalTo: leadingAnchor),
            content.trailingAnchor.constraint(equalTo: trailingAnchor),
            content.topAnchor.constraint(equalTo: topAnchor, constant: 3),
            content.bottomAnchor.constraint(equalTo: bottomAnchor, constant: -3),
        ])
        addTrackingArea(NSTrackingArea(rect: .zero, options: [.mouseEnteredAndExited, .activeAlways, .inVisibleRect], owner: self))
        setAccessibilityElement(true)
        setAccessibilityRole(.button)
    }

    @available(*, unavailable)
    required init?(coder: NSCoder) { fatalError("not used") }

    /// The label set on the line, else what it shows, read now: its figures
    /// change without the line being made again.
    override func accessibilityLabel() -> String? {
        if let set = super.accessibilityLabel(), !set.isEmpty { return set }
        return Self.texts(in: self).map { $0 == "▶" ? "running" : $0 }.joined(separator: ", ")
    }

    private static func texts(in view: NSView) -> [String] {
        if let field = view as? NSTextField { return field.stringValue.isEmpty ? [] : [field.stringValue] }
        return view.subviews.flatMap(texts)
    }

    /// The whole line takes the click, labels included.
    override func hitTest(_ point: NSPoint) -> NSView? { frame.contains(point) ? self : nil }
    override func acceptsFirstMouse(for event: NSEvent?) -> Bool { true }
    override func mouseEntered(with event: NSEvent) { setHovered(true) }
    override func mouseExited(with event: NSEvent) { setHovered(false) }
    override func mouseDown(with event: NSEvent) {}
    override func mouseUp(with event: NSEvent) {
        guard bounds.contains(convert(event.locationInWindow, from: nil)) else { return }
        setHovered(false)
        onClick?()
    }

    override func accessibilityPerformPress() -> Bool {
        onClick?()
        return true
    }

    override func viewDidChangeEffectiveAppearance() {
        super.viewDidChangeEffectiveAppearance()
        updateHighlight()
    }

    private func setHovered(_ on: Bool) {
        isHovered = on
        updateHighlight()
    }

    private func updateHighlight() {
        effectiveAppearance.performAsCurrentDrawingAppearance {
            highlight.layer?.backgroundColor = NSColor.labelColor.withAlphaComponent(isSelected ? 0.14 : 0.08).cgColor
        }
        highlight.isHidden = !(isHovered || isSelected)
    }
}

/// Start at login's controls, for the welcome and for Settings: the
/// checkbox, the line under it, and the button to System Settings while
/// macOS waits for approval. Each container lays them out and handles the
/// toggle; `update()` reads macOS's record (`LoginItem`) afresh.
@MainActor
final class LoginItemControls: NSObject {
    let checkbox = NSButton(checkboxWithTitle: "Start at login", target: nil, action: nil)
    let explanation = UI.wrapping("", size: 11)
    let approve = UI.button("Open Login Items…", target: nil, action: #selector(openLoginItems))
    /// The checkbox was clicked, to this.
    var onToggle: ((Bool) -> Void)?

    override init() {
        super.init()
        checkbox.target = self
        checkbox.action = #selector(toggled)
        approve.target = self
        update()
    }

    /// Shows macOS's record as it is now. The line and the button are hidden
    /// when they have nothing to say.
    func update() {
        let state = LoginItem.state
        checkbox.isEnabled = state != .unavailable
        checkbox.state = state == .on || state == .needsApproval ? .on : .off
        explanation.stringValue = LoginItem.explanation
        explanation.isHidden = explanation.stringValue.isEmpty
        approve.isHidden = state != .needsApproval
    }

    @objc private func toggled() {
        onToggle?(checkbox.state == .on)
    }

    @objc private func openLoginItems() {
        LoginItem.openSystemSettings()
    }
}

/// Small builders shared by the panel and Settings.
@MainActor
enum UI {
    static func label(_ text: String, size: CGFloat = 13, weight: NSFont.Weight = .regular, color: NSColor = .labelColor) -> NSTextField {
        let label = NSTextField(labelWithString: text)
        label.font = .systemFont(ofSize: size, weight: weight)
        label.textColor = color
        label.lineBreakMode = .byTruncatingTail
        return label
    }

    /// Digits that keep their width (totals, keys, the clock).
    static func figure(_ text: String, size: CGFloat = 12, weight: NSFont.Weight = .regular, color: NSColor = .secondaryLabelColor) -> NSTextField {
        let label = NSTextField(labelWithString: text)
        label.font = .monospacedDigitSystemFont(ofSize: size, weight: weight)
        label.textColor = color
        return label
    }

    /// A line of small print under a setting.
    static func hint(_ text: String) -> NSTextField {
        label(text, size: 11, color: .secondaryLabelColor)
    }

    /// Takes the room left in a row, pushing what follows it to the end.
    static func spacer() -> NSView {
        let spacer = NSView()
        spacer.setContentHuggingPriority(.init(1), for: .horizontal)
        return spacer
    }

    static func wrapping(_ text: String, size: CGFloat = 12, color: NSColor = .secondaryLabelColor) -> NSTextField {
        let label = NSTextField(wrappingLabelWithString: text)
        label.font = .systemFont(ofSize: size)
        label.textColor = color
        return label
    }

    static func separator() -> NSBox {
        let box = NSBox()
        box.boxType = .separator
        return box
    }

    static func row(_ views: [NSView], spacing: CGFloat = 6) -> NSStackView {
        let stack = NSStackView(views: views)
        stack.orientation = .horizontal
        stack.alignment = .firstBaseline
        stack.spacing = spacing
        return stack
    }

    static func button(_ title: String, target: AnyObject?, action: Selector, small: Bool = true) -> NSButton {
        let button = NSButton(title: title, target: target, action: action)
        button.bezelStyle = .push
        if small {
            button.controlSize = .small
            button.font = .systemFont(ofSize: NSFont.systemFontSize(for: .small))
        }
        return button
    }

    /// A line that acts as a menu item does, as at the foot of the menu
    /// bar's own panels (Control Center's "Wi-Fi Settings…"): the title at
    /// the left in the standard label colour, its key equivalent at the
    /// right where it has one, and the slot lines' rounded hover highlight.
    static func menuItem(_ title: String, shortcut: String? = nil, action: @escaping () -> Void) -> ClickableRow {
        var views: [NSView] = [label(title), spacer()]
        if let shortcut { views.append(label(shortcut, color: .secondaryLabelColor)) }
        let item = ClickableRow(content: row(views))
        item.onClick = action
        item.setAccessibilityLabel(title)
        return item
    }

    /// The panel's rounded corners, as a mask for its visual-effect view.
    static func roundedMask(radius: CGFloat) -> NSImage {
        let edge = radius * 2 + 1
        let image = NSImage(size: NSSize(width: edge, height: edge), flipped: false) { rect in
            NSColor.black.setFill()
            NSBezierPath(roundedRect: rect, xRadius: radius, yRadius: radius).fill()
            return true
        }
        image.capInsets = NSEdgeInsets(top: radius, left: radius, bottom: radius, right: radius)
        image.resizingMode = .stretch
        return image
    }
}
