import AppIntents
import BackgroundTasks
import UIKit
import WidgetKit

/// What Reporter does off its own screen: it keeps the widgets' files current,
/// and carries out what Siri, Shortcuts, controls and widget buttons ask.
///
/// Books on screen are used through their session; others are opened with no
/// page, used and closed. One job at a time: two engines never write the same
/// books at once.
@MainActor
final class ReporterOutside: ReporterActions {
    /// In project.yml's BGTaskSchedulerPermittedIdentifiers.
    nonisolated static let refreshTask = "com.zmre.ledgeline.reporter.refresh"
    /// iOS decides when it really runs.
    private static let refreshAfter: TimeInterval = 30 * 60

    private static var only: ReporterOutside?

    static func shared(for model: AppModel) -> ReporterOutside {
        if let only { return only }
        let made = ReporterOutside(model: model)
        self.only = made
        return made
    }

    private let model: AppModel
    private let files = WidgetStore()
    /// Apple Health; idle until it is turned on.
    private(set) lazy var health = HealthDesk(model: self.model, outside: self)
    /// The last job started; the next waits for it.
    private var last: Task<Void, Never>?
    /// An update for the open books is waiting its turn: one is enough.
    private var updateWaiting = false

    /// Settings' Apple Health row, on books that are open.
    static var healthDesk: HealthDesk? { self.only?.health }

    private init(model: AppModel) {
        self.model = model
    }

    /// `untilCancelled` ends the job when the caller is cancelled; any other
    /// is finished once asked for, so that no entry is left half logged.
    func inTurn<T: Sendable>(
        untilCancelled: Bool = false, _ job: @escaping @MainActor () async throws -> T
    ) async throws -> T {
        let before = self.last
        let task = Task { @MainActor in
            await before?.value
            return try await job()
        }
        self.last = Task { _ = try? await task.value }
        return try await withTaskCancellationHandler {
            try await task.value
        } onCancel: {
            if untilCancelled { task.cancel() }
        }
    }

    // MARK: Asked from outside

    func show(_ request: AppRequest, in books: UUID?) {
        self.model.store.reload()
        ReporterAppDelegate.perform(request, books)
    }

    func log(_ line: String, to tracker: TrackerAddress, unlessDone: Bool) async throws -> String {
        let (account, id) = (tracker.account, tracker.books)
        self.model.store.reload()
        guard let books = model.store.ledger(id) else { throw ReporterActionError.gone(LogLine.leaf(account)) }
        guard self.model.logAccess(to: books) != .locked else { throw ReporterActionError.locked(books.name) }
        return try await self.inTurn {
            // The job before this one may have logged it, and has renewed the
            // files by now.
            if unlessDone, self.files?.trackers(id)?.isDone(tracker, on: LogLine.iso(.now)) == true {
                return LogLine.leaf(account)
            }
            let what = try await self.withEngine(books) { engine in
                if unlessDone {
                    // Another device may have logged it since the files were written.
                    await self.reread(books, engine: engine)
                    if self.files?.trackers(id)?.isDone(tracker, on: LogLine.iso(.now)) == true { return LogLine.leaf(account) }
                }
                let client = TrackClient(engine: engine, origin: self.model.config.origin)
                let pick = TrackClient.Pick(account: account, from: nil, commodity: nil, journal: tracker.journal)
                let answer = try await client.quick(line: line, date: LogLine.iso(.now), pick: pick, log: true)
                guard answer.logged != nil else {
                    throw ReporterActionError.refused("Nothing was logged: \(LogLine.leaf(account)) needs a clearer value.")
                }
                Log.info("outside: wrote an entry")
                // Written already: a widget that lags is no reason to say it failed.
                await self.update(books, engine: engine)
                return answer.preview?.what ?? LogLine.leaf(account)
            }
            if self.model.session?.ledgerID == id { await ReporterRouter.desk.load() }
            return what
        }
    }

    /// Reads what changed on disk, for the page too when it is open, and
    /// renews the widgets' files.
    private func reread(_ books: SavedBooks, engine: any Engine) async {
        if let session = self.model.session, session.ledgerID == books.id {
            await session.refresh(reason: "widget")
        } else {
            _ = try? await engine.refresh()
        }
        await self.update(books, engine: engine)
    }

    private func withEngine<T>(_ books: SavedBooks, _ use: (any Engine) async throws -> T) async throws -> T {
        if let session = model.session, session.ledgerID == books.id { return try await use(session.engine) }
        let opened = try await BooksSession.openEngine(
            books, store: self.model.store, coordinator: self.model.coordinator, config: self.model.config
        )
        // The access has to outlive the engine's last read and write.
        defer { withExtendedLifetime(opened) {} }
        return try await use(opened.engine)
    }

    // MARK: The widgets' files

    /// The open books may say something new.
    func booksChanged() {
        guard !self.updateWaiting, self.model.session != nil else { return }
        self.updateWaiting = true
        Task {
            try? await self.inTurn {
                self.updateWaiting = false
                guard let session = self.model.session, let books = self.model.store.ledger(session.ledgerID) else { return }
                await self.update(books, engine: session.engine)
            }
        }
    }

    /// Just opened: what another app took away while this one wasn't running
    /// goes from the screen now, not when the user leaves.
    func started() {
        self.health.started()
        guard let files else { return }
        Task { try? await self.inTurn { self.clear(files) } }
    }

    /// A switch was turned, or the list changed.
    func settingsChanged() {
        Task { try? await self.inTurn { await self.sync(rereading: false) } }
    }

    /// Something other than the page wrote to books `id` (`nil`: only the
    /// widgets' files are out of date).
    func renew(_ id: UUID?) async {
        if let id, let session = self.model.session, session.ledgerID == id { await session.refresh(reason: "health") }
        try? await self.inTurn {
            guard let id else { return await self.sync(rereading: true) }
            guard let books = self.model.store.ledger(id), books.allowsWidgets else { return }
            try await self.withEngine(books) { await self.update(books, engine: $0) }
        }
    }

    func updateHealth() async throws -> String {
        try await self.health.updateFromOutside()
    }

    /// iOS gives a few seconds to finish.
    func leftTheScreen() {
        self.scheduleRefresh()
        let time = BackgroundTime(name: "widgets")
        Task {
            try? await self.inTurn {
                if let session = self.model.session, let books = self.model.store.ledger(session.ledgerID) {
                    await self.update(books, engine: session.engine)
                }
                await self.sync(rereading: false)
            }
            time.end()
        }
    }

    func refreshInBackground() async {
        self.scheduleRefresh()
        self.model.store.reload()
        // iOS cancels this when its time is up.
        try? await self.inTurn(untilCancelled: true) { await self.sync(rereading: true) }
    }

    private func scheduleRefresh() {
        guard self.model.store.ledgers.contains(where: \.allowsWidgets) else { return }
        let request = BGAppRefreshTaskRequest(identifier: Self.refreshTask)
        request.earliestBeginDate = Date(timeIntervalSinceNow: Self.refreshAfter)
        do {
            try BGTaskScheduler.shared.submit(request)
        } catch {
            Log.info("outside: no background refresh: \(error.localizedDescription)")
        }
    }

    /// Files for the books that allow them, and for no others. `rereading`
    /// also renews the ones that are there.
    private func sync(rereading: Bool) async {
        guard let files else { return }
        for books in self.clear(files) where !Task.isCancelled {
            if !rereading, files.index(books.id) != nil {
                self.save(books, in: files)
                continue
            }
            do {
                try await self.withEngine(books) { engine in
                    if rereading { _ = try await engine.refresh() }
                    await self.update(books, engine: engine)
                }
            } catch {
                Log.info("outside: \(books.id) not opened for widgets: \(error.localizedDescription)")
            }
        }
    }

    /// Takes away the files of books that aren't allowed, or that another app
    /// has emptied, and has iOS redraw. Returns the books that are allowed.
    @discardableResult
    private func clear(_ files: WidgetStore) -> [SavedBooks] {
        // Another app may have changed the list since.
        self.model.store.reload()
        let allowed = self.model.store.ledgers.filter { $0.allowsWidgets && !self.model.store.needsAccess($0) }
        for id in files.folders where !allowed.contains(where: { $0.id == id }) {
            do {
                try files.remove(id)
                Log.info("outside: removed the widget files of \(id)")
                self.redraw()
            } catch {
                Log.info("outside: could not remove widget files: \(error.localizedDescription)")
            }
        }
        return allowed
    }

    /// As the list says now: here or in another app, the switch may have been
    /// turned off, or the books removed.
    private func stillAllowed(_ id: UUID) -> Bool {
        self.model.store.reload()
        return self.model.store.ledger(id)?.allowsWidgets == true
    }

    private func update(_ books: SavedBooks, engine: any Engine) async {
        guard let files, let engine = engine as? ReporterEngine, self.stillAllowed(books.id) else { return }
        self.save(books, in: files)
        // Not allowed any more by the time they were written: they go again.
        defer {
            if !self.stillAllowed(books.id) {
                try? files.remove(books.id)
                self.redraw()
            }
        }
        do {
            let written = try await engine.app.writeWidgetFiles(folder: files.folder(books.id).path(percentEncoded: false))
            Log.info("outside: \(written.blocks) block(s) for widgets in \(written.durationMs)ms, changed=\(written.changed)")
            let here = self.health.here
            let healthChanged = files.save(health: here?.books == books.id ? here?.recorded : nil, for: books.id)
            guard written.changed || healthChanged else { return }
            // Something was logged since: "Not logged" is out of date.
            files.save(nil, for: books.id)
            self.redraw()
        } catch {
            Log.info("outside: widget files not written: \(error.localizedDescription)")
        }
    }

    private func save(_ books: SavedBooks, in files: WidgetStore) {
        let entry = WidgetBooks(id: books.id, name: books.name, logsDirectly: books.logsDirectly)
        if (try? files.save(entry)) == true { self.redraw() }
    }

    private func redraw() {
        WidgetCenter.shared.reloadAllTimelines()
        ControlCenter.shared.reloadAllControls()
        ReporterPhrases.updateAppShortcutParameters()
    }
}

/// Time to finish after the app leaves the screen, until `end` or iOS's limit.
@MainActor
final class BackgroundTime {
    private var token = UIBackgroundTaskIdentifier.invalid

    init(name: String) {
        self.token = UIApplication.shared.beginBackgroundTask(withName: name) { [weak self] in
            MainActor.assumeIsolated { self?.end() }
        }
    }

    func end() {
        guard self.token != .invalid else { return }
        UIApplication.shared.endBackgroundTask(self.token)
        self.token = .invalid
    }
}
