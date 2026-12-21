import AppKit
import TimerFFI

/// A search field over a list of accounts: type to filter, ↑/↓ to move,
/// Return or a click to pick, Esc to clear the field and then to leave.
/// The panel's Other… and the pin pickers in Settings both use it.
@MainActor
final class AccountSearchView: NSView, NSSearchFieldDelegate {
    var onPick: ((TimerAccount) -> Void)?
    var onCancel: (() -> Void)?

    let field = NSSearchField()
    private let search: (String) -> [TimerAccount]
    private let list = NSStackView()
    private let empty = UI.label("No matching accounts", size: 12, color: .tertiaryLabelColor)
    private var results: [TimerAccount] = []
    private var rows: [ClickableRow] = []
    private var selected = 0

    /// `search` is `TimerCore.accounts(query:)`: best match first, at most 50.
    init(placeholder: String, visibleRows: Int = 8, search: @escaping (String) -> [TimerAccount]) {
        self.search = search
        super.init(frame: .zero)

        field.placeholderString = placeholder
        field.delegate = self
        field.sendsSearchStringImmediately = true
        field.focusRingType = .none

        list.orientation = .vertical
        list.alignment = .leading
        list.spacing = 0
        list.translatesAutoresizingMaskIntoConstraints = false

        let document = FlippedView()
        document.translatesAutoresizingMaskIntoConstraints = false
        document.addSubview(list)

        let scroll = NSScrollView()
        scroll.drawsBackground = false
        scroll.hasVerticalScroller = true
        scroll.autohidesScrollers = true
        scroll.documentView = document
        scroll.translatesAutoresizingMaskIntoConstraints = false

        empty.isHidden = true
        let stack = NSStackView(views: [field, scroll, empty])
        stack.orientation = .vertical
        stack.alignment = .leading
        stack.spacing = 6
        stack.translatesAutoresizingMaskIntoConstraints = false
        addSubview(stack)

        NSLayoutConstraint.activate([
            stack.leadingAnchor.constraint(equalTo: leadingAnchor),
            stack.trailingAnchor.constraint(equalTo: trailingAnchor),
            stack.topAnchor.constraint(equalTo: topAnchor),
            stack.bottomAnchor.constraint(equalTo: bottomAnchor),
            field.widthAnchor.constraint(equalTo: stack.widthAnchor),
            scroll.widthAnchor.constraint(equalTo: stack.widthAnchor),
            scroll.heightAnchor.constraint(equalToConstant: CGFloat(visibleRows) * 24),
            document.leadingAnchor.constraint(equalTo: scroll.contentView.leadingAnchor),
            document.trailingAnchor.constraint(equalTo: scroll.contentView.trailingAnchor),
            document.topAnchor.constraint(equalTo: scroll.contentView.topAnchor),
            list.leadingAnchor.constraint(equalTo: document.leadingAnchor, constant: 6),
            list.trailingAnchor.constraint(equalTo: document.trailingAnchor, constant: -6),
            list.topAnchor.constraint(equalTo: document.topAnchor),
            list.bottomAnchor.constraint(equalTo: document.bottomAnchor),
        ])
    }

    @available(*, unavailable)
    required init?(coder: NSCoder) { fatalError("not used") }

    /// Starts over: an empty field and the unfiltered list.
    func reset() {
        field.stringValue = ""
        reload()
    }

    func focus() {
        window?.makeFirstResponder(field)
    }

    private func reload() {
        results = search(field.stringValue)
        for row in rows { row.removeFromSuperview() }
        rows = results.map { account in
            let name = UI.label(account.label)
            name.setContentCompressionResistancePriority(.defaultHigh, for: .horizontal)
            let full = UI.label(account.account, size: 11, color: .tertiaryLabelColor)
            full.alignment = .right
            full.lineBreakMode = .byTruncatingHead
            full.setContentCompressionResistancePriority(.defaultLow, for: .horizontal)
            full.setContentHuggingPriority(.defaultLow, for: .horizontal)
            let row = ClickableRow(content: UI.row([name, full], spacing: 8))
            row.onClick = { [weak self] in self?.onPick?(account) }
            return row
        }
        for row in rows {
            list.addArrangedSubview(row)
            row.widthAnchor.constraint(equalTo: list.widthAnchor).isActive = true
        }
        empty.isHidden = !results.isEmpty
        select(0)
    }

    private func select(_ index: Int) {
        guard !rows.isEmpty else { return }
        selected = min(max(index, 0), rows.count - 1)
        for (offset, row) in rows.enumerated() {
            row.isSelected = offset == selected
        }
        let row = rows[selected]
        row.scrollToVisible(row.bounds.insetBy(dx: 0, dy: -4))
    }

    // MARK: NSSearchFieldDelegate

    func controlTextDidChange(_ obj: Notification) {
        reload()
    }

    func control(_ control: NSControl, textView: NSTextView, doCommandBy commandSelector: Selector) -> Bool {
        switch commandSelector {
        case #selector(NSResponder.moveUp(_:)):
            select(selected - 1)
        case #selector(NSResponder.moveDown(_:)):
            select(selected + 1)
        case #selector(NSResponder.insertNewline(_:)):
            if results.indices.contains(selected) { onPick?(results[selected]) } else { NSSound.beep() }
        case #selector(NSResponder.cancelOperation(_:)):
            if field.stringValue.isEmpty {
                onCancel?()
            } else {
                field.stringValue = ""
                reload()
            }
        default:
            return false
        }
        return true
    }
}

private final class FlippedView: NSView {
    override var isFlipped: Bool { true }
}
