import SwiftUI
import UIKit

/// The hamburger: the page's sections (the active one checked), its actions,
/// then the app's own. UIKit's button, not SwiftUI's `Menu`, which doesn't say
/// when it opens: the bar it hangs from has to stay while it is.
struct LedgerMenu: View {
    let session: BooksSession
    /// "Switch Ledger".
    let switchLabel: String
    /// The app's own items (`ShellConfig.menuItems`).
    let items: [NativeMenuItem]
    /// Keep Screen On, for a page that fills the screen.
    let awake: ScreenAwake?
    @Binding var open: Bool
    let switchLedger: () -> Void

    var body: some View {
        MenuButton(menu: self.menu, open: self.$open)
    }

    private var menu: UIMenu {
        UIMenu(children: [
            UIMenu(options: .displayInline, children: self.session.info.sections.map(self.section)),
            UIMenu(options: .displayInline, children: self.session.info.actions.map(self.action)),
            UIMenu(options: .displayInline, children: self.own)
        ])
    }

    private func section(_ section: PageSection) -> UIAction {
        let page = self.session.page
        let image = (section.active ? "checkmark" : section.symbol).flatMap(UIImage.init(systemName:))
        return UIAction(title: section.label, image: image) { _ in
            Task {
                let ok = await NativeBridge.navigate(section.id, in: page)
                if !ok { Log.info("bridge: navigate \(section.id) declined") }
            }
        }
    }

    private func action(_ action: PageAction) -> UIAction {
        let page = self.session.page
        return UIAction(
            title: action.label, image: action.icon.flatMap(UIImage.init(systemName:)),
            attributes: action.destructive ? .destructive : []
        ) { _ in
            Task {
                let ok = await NativeBridge.action(action.id, in: page)
                if !ok { Log.info("bridge: action \(action.id) declined") }
            }
        }
    }

    private var own: [UIAction] {
        let session = self.session
        let awake = self.awake.map { awake in
            UIAction(
                title: "Keep Screen On", image: UIImage(systemName: "sun.max"), state: awake.isOn ? .on : .off
            ) { _ in awake.isOn.toggle() }
        }
        let refresh = UIAction(title: "Refresh", image: UIImage(systemName: "arrow.clockwise")) { _ in
            Task { await session.refresh(reason: "menu", refetchPage: true) }
        }
        let items = self.items.map { item in
            UIAction(title: item.label, image: UIImage(systemName: item.systemImage)) { _ in item.action() }
        }
        let home = UIAction(title: self.switchLabel, image: UIImage(systemName: "books.vertical")) { _ in
            self.switchLedger()
        }
        return [awake, refresh].compactMap(\.self) + items + [home]
    }
}

private struct MenuButton: UIViewRepresentable {
    let menu: UIMenu
    @Binding var open: Bool

    func makeUIView(context _: Context) -> Button {
        let button = Button(type: .system)
        button.setImage(UIImage(systemName: "line.3.horizontal"), for: .normal)
        button.tintColor = .label
        button.accessibilityLabel = "Menu"
        button.showsMenuAsPrimaryAction = true
        return button
    }

    func updateUIView(_ button: Button, context _: Context) {
        button.menu = self.menu
        button.opened = { self.open = $0 }
    }

    func sizeThatFits(_: ProposedViewSize, uiView _: Button, context _: Context) -> CGSize? {
        CGSize(width: 36, height: 36)
    }

    final class Button: UIButton {
        var opened: (Bool) -> Void = { _ in }

        override func contextMenuInteraction(
            _ interaction: UIContextMenuInteraction, willDisplayMenuFor configuration: UIContextMenuConfiguration,
            animator: (any UIContextMenuInteractionAnimating)?
        ) {
            super.contextMenuInteraction(interaction, willDisplayMenuFor: configuration, animator: animator)
            self.opened(true)
        }

        override func contextMenuInteraction(
            _ interaction: UIContextMenuInteraction, willEndFor configuration: UIContextMenuConfiguration,
            animator: (any UIContextMenuInteractionAnimating)?
        ) {
            super.contextMenuInteraction(interaction, willEndFor: configuration, animator: animator)
            self.opened(false)
        }
    }
}
