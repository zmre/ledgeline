import SwiftUI
import UIKit

/// The app's root: the saved list, with the open entry pushed on top, and
/// the privacy cover whenever the scene is not active. Shared by both apps.
struct RootView: View {
    @Environment(AppModel.self) private var model
    @Environment(\.scenePhase) private var scenePhase

    var body: some View {
        @Bindable var model = model
        NavigationStack(path: $model.path) {
            BooksListView()
                // Keyed by the route: SwiftUI would otherwise reuse the screen
                // at that position, with the old ledger's session in its state.
                .navigationDestination(for: Route.self) { route in
                    BooksScreen(route: route).id(route)
                }
        }
        .overlay { self.model.config.overlay?(self.model) }
        // The app switcher's snapshot is taken while the scene is inactive:
        // cover the figures before it is. A locked ledger (Face ID)
        // keeps the cover, with a way to unlock, until the owner does.
        .overlay {
            if self.scenePhase != .active || self.model.lock.locked {
                PrivacyCover(
                    name: self.model.config.displayName,
                    image: self.model.config.coverImage,
                    leaveLabel: self.model.config.wording.listTitle,
                    locked: self.model.lock.locked,
                    unlock: { self.model.unlock() },
                    leave: { self.model.showHome() }
                )
                .transition(.opacity)
            }
        }
        .onChange(of: self.scenePhase) { _, phase in
            switch phase {
            case .active: self.model.didBecomeActive()
            case .background: self.model.didEnterBackground()
            default: break
            }
        }
        .task { self.model.reopenLastBooks() }
        #if DEBUG
        // Screenshots without a tap: `SIMCTL_CHILD_LEDGELINE_OPEN_SAMPLE=1
        // xcrun simctl launch …` opens the sample ledger at launch;
        // `SIMCTL_CHILD_LEDGELINE_OPEN_URL="ledgeline-app://open?books=<id>"`
        // hands the app that URL (`simctl openurl` asks first, with a tap).
        .task {
            let environment = ProcessInfo.processInfo.environment
            if environment["LEDGELINE_OPEN_SAMPLE"] == "1" {
                self.model.store.addSample()
                if let sample = self.model.store.ledgers.first(where: { $0.scope == .sample }) {
                    // Nobody is there to unlock it: the sample only, in a debug build.
                    self.model.store.setRequiresUnlock(sample.id, false)
                    self.model.path = [.ledger(sample.id)]
                }
            }
            if let link = environment["LEDGELINE_OPEN_URL"], let url = URL(string: link) {
                await UIApplication.shared.open(url)
            }
        }
        #endif
    }
}

/// Opaque, with the app's icon: what the app switcher shows instead of the
/// ledger, and what a locked ledger shows until the owner unlocks it.
struct PrivacyCover: View {
    /// The app's name and its cover image (`ShellConfig`).
    let name: String
    let image: String
    /// The way back to the list ("Ledgers").
    let leaveLabel: String
    var locked = false
    var unlock: () -> Void = {}
    var leave: () -> Void = {}

    var body: some View {
        ZStack {
            Color(uiColor: .systemBackground)
            VStack(spacing: 16) {
                if let icon = UIImage(named: self.image) {
                    Image(uiImage: icon)
                        .resizable()
                        .frame(width: 96, height: 96)
                        .clipShape(RoundedRectangle(cornerRadius: 22, style: .continuous))
                }
                Text(self.name).font(.title2.weight(.semibold))
                if self.locked {
                    Button("Unlock with \(AppLock.methodName)", systemImage: AppLock.methodSymbol, action: self.unlock)
                        .buttonStyle(.borderedProminent)
                        .padding(.top, 8)
                    Button(self.leaveLabel, action: self.leave)
                }
            }
        }
        .ignoresSafeArea()
        .accessibilityHidden(!self.locked)
    }
}

/// The home screen's title: the app's icon beside its name.
struct AppTitle: View {
    /// `ShellConfig.displayName` and `.coverImage`.
    let name: String
    let image: String
    /// Follows Dynamic Type with the name, up to what fits in the bar.
    @ScaledMetric(relativeTo: .headline) private var iconSize: CGFloat = 26

    /// The cover PNGs are the Mac app's icons: the tile is 824 of their 1024
    /// px, inside a transparent margin. Scaled by this, the tile itself fills
    /// the icon's frame (the margin is transparent, so overflowing is fine).
    private static let marginScale: CGFloat = 1024 / 824

    var body: some View {
        HStack(spacing: 8) {
            if let icon = UIImage(named: self.image) {
                let side = min(self.iconSize, 36)
                Image(uiImage: icon)
                    .resizable()
                    .interpolation(.high)
                    .scaledToFit()
                    .scaleEffect(Self.marginScale)
                    .frame(width: side, height: side)
                    .accessibilityHidden(true)
            }
            Text(self.name)
                .font(.headline)
                .lineLimit(1)
                .minimumScaleFactor(0.8)
        }
        .accessibilityElement(children: .combine)
        .accessibilityAddTraits(.isHeader)
        // The bar caps how far the name grows: a long press shows it large.
        .accessibilityShowsLargeContentViewer {
            Text(self.name)
        }
    }
}

/// The home screen: saved entries, add / rename / remove, and "Allow
/// access" for an entry this app has no grant of its own for.
struct BooksListView: View {
    @Environment(AppModel.self) private var model
    @Environment(BooksStore.self) private var store
    @State private var renaming: SavedBooks?
    @State private var newName = ""
    @State private var pickedFolder: PickedFolder?

    var body: some View {
        List {
            Section {
                ForEach(self.store.ledgers) { ledger in
                    self.row(ledger)
                        .contextMenu {
                            Button("Rename", systemImage: "pencil") { self.beginRename(ledger) }
                            Toggle(isOn: self.requireUnlockBinding(ledger)) {
                                Label("Require \(AppLock.methodName)", systemImage: AppLock.methodSymbol)
                            }
                            if self.model.config.logs, ledger.requiresUnlock {
                                Toggle(isOn: self.logWithoutUnlockBinding(ledger)) {
                                    Label("Log Without Unlocking", systemImage: "square.and.pencil")
                                }
                            }
                            if self.model.config.logs {
                                Toggle(isOn: self.allowInWidgetsBinding(ledger)) {
                                    Label("Allow in Widgets", systemImage: "widget.small")
                                }
                            }
                            if !ledger.located.isEmpty {
                                // Picks made with Locate… for includes outside
                                // the folder. Forgetting one makes the next
                                // open ask for it again.
                                Menu("Located Files", systemImage: "link") {
                                    ForEach(ledger.locatedPaths, id: \.self) { path in
                                        Button("Forget \(path)", systemImage: "trash", role: .destructive) {
                                            self.store.forgetLocated(ledger.id, path: path)
                                        }
                                    }
                                }
                            }
                            Button("Remove", systemImage: "trash", role: .destructive) { self.store.remove(ledger.id) }
                        }
                        .swipeActions {
                            Button("Remove", systemImage: "trash", role: .destructive) { self.store.remove(ledger.id) }
                            Button("Rename", systemImage: "pencil") { self.beginRename(ledger) }
                                .tint(.indigo)
                        }
                        .swipeActions(edge: .leading) {
                            Button(
                                ledger.requiresUnlock ? "No \(AppLock.methodName)" : "Require \(AppLock.methodName)",
                                systemImage: ledger.requiresUnlock ? "lock.open" : "lock"
                            ) { self.setRequiresUnlock(ledger, !ledger.requiresUnlock) }
                                .tint(.teal)
                        }
                }
            } header: {
                Text(self.wording.listTitle)
            } footer: {
                Text(self.wording.listFooter)
            }
            if let notice = store.notice {
                Section {
                    Text(notice)
                    Button("Dismiss") { self.store.notice = nil }
                }
            }
            if let error = store.lastError {
                Section("Last error") {
                    Text(error).foregroundStyle(.red)
                    Button("Dismiss") { self.store.lastError = nil }
                }
            }
        }
        .overlay {
            if self.store.ledgers.isEmpty {
                ContentUnavailableView {
                    Label(self.wording.emptyTitle, systemImage: "book.closed")
                } description: {
                    Text(self.wording.emptyMessage)
                } actions: {
                    self.addMenu
                }
            }
        }
        // Which app this is: the two apps share this screen, and the list
        // (shared too) looks the same in both. The icon and name sit in the
        // bar, inline, so the list starts higher than under a large title.
        .navigationTitle(self.model.config.displayName)
        .navigationBarTitleDisplayMode(.inline)
        .toolbar {
            ToolbarItem(placement: .principal) {
                AppTitle(name: self.model.config.displayName, image: self.model.config.coverImage)
            }
            ToolbarItem(placement: .topBarTrailing) {
                self.addMenu
            }
        }
        .sheet(item: self.$pickedFolder) { folder in
            JournalChooser(folder: folder) { mainFile in
                Task {
                    if let ledger = await self.store.add(
                        folder: folder.access.url, mainFile: mainFile, replacing: folder.replacing
                    ) {
                        self.model.path = [.ledger(ledger.id)]
                    }
                }
            }
        }
        .alert("Rename \(self.wording.itemName)", isPresented: self.renamingBinding) {
            TextField("Name", text: self.$newName)
            Button("Cancel", role: .cancel) {}
            Button("Rename") {
                if let renaming { self.store.rename(renaming.id, to: self.newName) }
            }
        } message: {
            Text(self.wording.renameMessage)
        }
    }

    private var wording: ShellWording {
        self.model.config.wording
    }

    /// An entry this app can open is a link to its screen; one it has no
    /// access to yet is a button that asks for it, then opens it.
    @ViewBuilder
    private func row(_ ledger: SavedBooks) -> some View {
        let sample = self.model.config.sample
        if self.store.needsAccess(ledger) {
            Button {
                Task {
                    if await AllowAccess.run(ledger, store: self.store) {
                        self.model.path = [.ledger(ledger.id)]
                    }
                }
            } label: {
                LedgerRow(ledger: ledger, sampleDescription: sample?.rowDescription, needsAccess: true)
            }
            .tint(.primary)
        } else {
            NavigationLink(value: Route.ledger(ledger.id)) {
                LedgerRow(ledger: ledger, sampleDescription: sample?.rowDescription, needsAccess: false)
            }
        }
    }

    private var addMenu: some View {
        Menu("Add \(self.wording.itemName)", systemImage: "plus") {
            if self.model.config.scopes.contains(.file) {
                Button("Open Journal File…", systemImage: "doc.text") { self.addFile() }
            }
            Button("Open Folder…", systemImage: "folder") { self.addFolder() }
            if self.model.config.sample != nil, !self.store.hasSample {
                Divider()
                Button("Add Sample \(self.wording.itemName)", systemImage: "book.closed") { self.store.addSample() }
            }
        }
    }

    private var renamingBinding: Binding<Bool> {
        Binding(get: { self.renaming != nil }, set: { if !$0 { self.renaming = nil } })
    }

    private func requireUnlockBinding(_ ledger: SavedBooks) -> Binding<Bool> {
        Binding(
            get: { self.store.ledger(ledger.id)?.requiresUnlock ?? true },
            set: { self.setRequiresUnlock(ledger, $0) }
        )
    }

    /// Allowing it asks the owner first, as turning the lock off does.
    private func logWithoutUnlockBinding(_ ledger: SavedBooks) -> Binding<Bool> {
        Binding(get: { ledger.logWithoutUnlock == true }, set: { allowed in
            guard allowed else {
                self.store.setLogWithoutUnlock(ledger.id, false)
                return
            }
            Task {
                guard await self.model.lock.authenticate(reason: "Log into \(ledger.name) without unlocking") else { return }
                self.store.setLogWithoutUnlock(ledger.id, true)
            }
        })
    }

    /// Anyone who can see the phone can read a widget: books that ask for Face
    /// ID ask their owner first.
    private func allowInWidgetsBinding(_ ledger: SavedBooks) -> Binding<Bool> {
        Binding(get: { ledger.allowsWidgets }, set: { allowed in
            guard allowed, ledger.requiresUnlock else {
                self.store.setAllowInWidgets(ledger.id, allowed)
                return
            }
            Task {
                guard await self.model.lock.authenticate(reason: "Show \(ledger.name) in widgets and Siri") else { return }
                self.store.setAllowInWidgets(ledger.id, true)
            }
        })
    }

    /// Turning the lock ON needs nothing; turning it OFF asks the owner first,
    /// or anyone holding the unlocked phone could switch it off.
    private func setRequiresUnlock(_ ledger: SavedBooks, _ required: Bool) {
        if required {
            self.store.setRequiresUnlock(ledger.id, true)
            return
        }
        Task {
            guard await self.model.lock.authenticate(reason: "Stop asking before opening \(ledger.name)") else { return }
            self.store.setRequiresUnlock(ledger.id, false)
        }
    }

    private func beginRename(_ ledger: SavedBooks) {
        self.newName = ledger.name
        self.renaming = ledger
    }

    private func addFile() {
        DocumentPicker.pickJournal { url in
            guard let url else { return }
            Task {
                if let ledger = await self.store.add(file: url) {
                    self.model.path = [.ledger(ledger.id)]
                }
            }
        }
    }

    private func addFolder() {
        DocumentPicker.pickFolder { url in
            guard let url else { return }
            let access = ScopedAccess(url: url, scoped: url.startAccessingSecurityScopedResource())
            self.pickedFolder = PickedFolder(access: access, replacing: nil)
        }
    }
}

/// One saved entry: its name, and where its journal is (or that this app
/// still needs access to it).
private struct LedgerRow: View {
    let ledger: SavedBooks
    /// The sample's second line (`SampleBooks.rowDescription`).
    let sampleDescription: String?
    let needsAccess: Bool

    var body: some View {
        Label {
            VStack(alignment: .leading, spacing: 2) {
                HStack(spacing: 4) {
                    Text(self.ledger.name)
                    if self.ledger.requiresUnlock {
                        Image(systemName: "lock.fill")
                            .font(.caption2)
                            .foregroundStyle(.secondary)
                            .accessibilityLabel("Locked with \(AppLock.methodName)")
                    }
                }
                Text(self.ledger.scope == .sample
                    ? self.sampleDescription ?? ""
                    : Self.prettyLocation(self.ledger.location))
                    .font(.caption)
                    .foregroundStyle(.secondary)
                    .lineLimit(2)
                    .truncationMode(.middle)
                if self.needsAccess {
                    Label("Allow access", systemImage: "lock.open")
                        .font(.caption.weight(.semibold))
                        .foregroundStyle(Color.accentColor)
                }
            }
        } icon: {
            Image(systemName: self.symbol)
        }
    }

    /// The stored path, with the system's long container prefixes named the
    /// way Files names them.
    static func prettyLocation(_ path: String) -> String {
        let prefixes = [
            ("/private/var/mobile/Library/Mobile Documents/com~apple~CloudDocs", "iCloud Drive"),
            ("/var/mobile/Library/Mobile Documents/com~apple~CloudDocs", "iCloud Drive"),
        ]
        for (prefix, name) in prefixes where path.hasPrefix(prefix) {
            return name + path.dropFirst(prefix.count)
        }
        return path
    }

    private var symbol: String {
        switch self.ledger.scope {
        case .sample: "book.closed"
        case .file: "doc.text"
        case .folder: "folder"
        }
    }
}

/// "Allow access": this app has no grant of its own for `entry`, or
/// its grant no longer resolves. First the stored bookmarks, the other app's
/// included (`BooksStore.access`, which logs whether it resolved);
/// failing that, the folder picker (the file picker, for a single-file
/// entry) opened at the saved folder, and the pick becomes this app's grant.
@MainActor
enum AllowAccess {
    /// True when this app can now open `entry`.
    static func run(_ entry: SavedBooks, store: BooksStore) async -> Bool {
        if !entry.bookmarks.isEmpty, (try? await store.access(entry)) != nil {
            return true
        }
        let start = entry.savedFolder
        let picked: URL? = await withCheckedContinuation { continuation in
            if entry.scope == .file {
                DocumentPicker.pickJournal(start: start) { continuation.resume(returning: $0) }
            } else {
                DocumentPicker.pickFolder(start: start) { continuation.resume(returning: $0) }
            }
        }
        guard let picked else { return false }
        return await store.grant(entry.id, url: picked)
    }
}
