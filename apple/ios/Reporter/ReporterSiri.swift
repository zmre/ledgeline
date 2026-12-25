import AppIntents

// What only the app offers: Siri's phrases and the Shortcuts actions that
// write. In the widget extension too, iOS might run them there, where the
// books can't be opened.

/// "Log Run": writes an entry without showing the app, so an automation can.
struct LogValueIntent: AppIntent {
    static let title: LocalizedStringResource = "Log a Value"
    static let description = IntentDescription("Writes one entry to a tracker, dated today, without opening Reporter.")
    static let supportedModes: IntentModes = .background
    static let authenticationPolicy = IntentAuthenticationPolicy.requiresAuthentication

    @Parameter(title: "Tracker") var tracker: TrackerEntity
    @Parameter(title: "Value", description: "As in the log sheet: 3.5, 45m, 1h30m. Leave it out for a check.")
    var value: String?
    @Parameter(title: "Note") var note: String?

    static var parameterSummary: some ParameterSummary {
        Summary("Log \(\.$value) to \(\.$tracker)") { \.$note }
    }

    @MainActor
    func perform() async throws -> some IntentResult & ReturnsValue<String> & ProvidesDialog {
        var word = ""
        if !self.tracker.isCheck {
            let unit = self.tracker.unit.map { " \($0)" } ?? ""
            let given = if let value { value } else {
                try await self.$value.requestValue("How many\(unit) for \(self.tracker.name)?")
            }
            guard let number = LogLine.number(given) else { throw ReporterActionError.refused("There was no value to log.") }
            word = number
        }
        do {
            let entry = try await ReporterActionHost.actions()
                .log(LogLine.line(word, note: self.note ?? ""), to: self.tracker.address, unlessDone: false)
            // An entry for a check reads "done pushups".
            let what = self.tracker.isCheck ? self.tracker.name : entry
            return .result(value: what, dialog: "Logged \(what).")
        } catch let error as ReporterActionError {
            throw error
        } catch {
            throw ReporterActionError.refused("Not logged: \(error.localizedDescription)")
        }
    }
}

/// For an automation, such as when a workout ends.
struct UpdateHealthIntent: AppIntent {
    static let title: LocalizedStringResource = "Update Health Data"
    static let description = IntentDescription("Reads Apple Health into your books now, without opening Reporter. The device has to be unlocked.")
    static let supportedModes: IntentModes = .background

    @MainActor
    func perform() async throws -> some IntentResult & ProvidesDialog {
        let books = try await ReporterActionHost.actions().updateHealth()
        return .result(dialog: "Health data in \(books) is up to date.")
    }
}

struct OpenDashboardIntent: OpenIntent {
    static let title: LocalizedStringResource = "Open Dashboard"
    static let description = IntentDescription("Opens a dashboard in Reporter.")

    @Parameter(title: "Dashboard") var target: ReportEntity

    static var parameterSummary: some ParameterSummary {
        Summary("Open \(\.$target)")
    }

    @MainActor
    func perform() async throws -> some IntentResult {
        guard let address = self.target.address else { throw ReporterActionError.gone(self.target.title) }
        try ReporterActionHost.actions().show(.report(path: address.name), in: address.books)
        return .result()
    }
}

struct ReporterPhrases: AppShortcutsProvider {
    static var appShortcuts: [AppShortcut] {
        AppShortcut(
            intent: LogInReporter(), phrases: ["Log in \(.applicationName)", "Log something in \(.applicationName)"],
            shortTitle: "Log", systemImageName: "square.and.pencil"
        )
        AppShortcut(
            intent: LogValueIntent(), phrases: ["Log \(\.$tracker) in \(.applicationName)", "Add \(\.$tracker) in \(.applicationName)"],
            shortTitle: "Log a Value", systemImageName: "plus.circle"
        )
        AppShortcut(
            intent: OpenDashboardIntent(), phrases: ["Open \(\.$target) in \(.applicationName)", "Show \(\.$target) in \(.applicationName)"],
            shortTitle: "Open Dashboard", systemImageName: "square.grid.2x2"
        )
    }
}
