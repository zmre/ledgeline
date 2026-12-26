import SwiftUI

/// Where the Apple Health sheet hangs: a view of its own, since a view shows
/// one sheet only and the log sheet has the other.
struct HealthSheetHost: View {
    @Bindable var desk: HealthDesk
    let isLocked: Bool

    var body: some View {
        Color.clear
            .sheet(isPresented: self.$desk.isShown) { HealthSheet(desk: self.desk) }
            // The privacy cover is under a sheet.
            .onChange(of: self.isLocked) { _, locked in
                if locked { self.desk.isShown = false }
            }
    }
}

/// Settings → Apple Health: setup, and once it is set up, what is written.
struct HealthSheet: View {
    let desk: HealthDesk
    @State private var problem: String?
    @State private var asks: Question?
    @Environment(\.scenePhase) private var scenePhase

    private enum Question: Identifiable {
        case remove
        case takeOver(String)
        var id: String {
            switch self {
            case .remove: "remove"
            case let .takeOver(writer): writer
            }
        }
    }

    var body: some View {
        NavigationStack {
            self.content
                .navigationTitle("Apple Health")
                .navigationBarTitleDisplayMode(.inline)
                .toolbar {
                    ToolbarItem(placement: .cancellationAction) {
                        Button("Close", systemImage: "xmark") { self.desk.isShown = false }.disabled(self.desk.work != nil)
                    }
                }
        }
        .interactiveDismissDisabled(self.desk.work != nil)
        .overlay {
            if self.scenePhase == .background { Color(uiColor: .systemBackground).ignoresSafeArea() }
        }
        .alert("Apple Health", isPresented: .init(get: { self.problem != nil }, set: { if !$0 { self.problem = nil } })) {
            Button("OK") {}
        } message: {
            Text(self.problem ?? "")
        }
        .confirmationDialog(self.title(self.asks), isPresented: .init(get: { self.asks != nil }, set: { if !$0 { self.asks = nil } }),
                            titleVisibility: .visible, presenting: self.asks) { question in
            switch question {
            case .remove: Button("Remove Files", role: .destructive) { self.run { try await self.desk.remove() } }
            case .takeOver: Button("Use This Device") { self.run { try await self.desk.resume() } }
            }
        } message: { question in
            switch question {
            case .remove: Text("Deletes the CSV files, their rules, the accounts and the dashboard, with any changes you made to them. "
                    + "Days that were imported stay in the journal, and Apple Health itself is not touched.")
            case let .takeOver(writer): Text("\(writer) stops writing to these books.")
            }
        }
    }

    private func title(_ question: Question?) -> String {
        if case .takeOver = question { return "Write from this device instead?" }
        return "Remove Health data from these books?"
    }

    private func run(_ job: @escaping () async throws -> Void) {
        Task {
            do {
                try await job()
            } catch {
                self.problem = HealthDesk.words(error)
            }
        }
    }

    @ViewBuilder private var content: some View {
        switch self.desk.state {
        case .loading:
            ProgressView()
        case let .unavailable(why):
            ContentUnavailableView("Not Available Here", systemImage: "heart.slash", description: Text(why))
        case let .failed(why):
            ContentUnavailableView {
                Label("Can't Read the Books", systemImage: "exclamationmark.triangle")
            } description: {
                Text(why)
            } actions: {
                Button("Try Again") { Task { await self.desk.load() } }
            }
        case let .off(journals):
            HealthSetupForm(desk: self.desk, journals: journals) { setup, start in
                self.run { try await self.desk.setUp(setup, from: start) }
            }
        case let .on(settings): self.on(settings)
        case let .paused(settings, writer): self.paused(settings, writer)
        }
    }

    private func on(_ settings: HealthSettings) -> some View {
        Form {
            Section {
                if let work = desk.work {
                    HStack { ProgressView().padding(.trailing, 6); Text(work) }
                } else {
                    Button("Update Now", systemImage: "arrow.clockwise") { self.run { try await self.desk.updateNow() } }
                }
            } footer: {
                if let here = desk.here {
                    if let problem = here.problem {
                        Label(problem, systemImage: "exclamationmark.triangle")
                    } else {
                        Text("Updated \(here.updated.formatted(.relative(presentation: .named))). Reporter also updates when you open it, "
                            + "and when iOS tells it that Health has something new: for steps, once an hour at most. "
                            + "That needs Background App Refresh, in iOS Settings → General.")
                    }
                }
            }
            HealthDataPicker(chosen: Set(settings.data), latest: self.desk.here?.latest ?? [:]) { data in
                self.run { try await self.desk.choose(data) }
            }
            .disabled(self.desk.work != nil)
            Section {
                LabeledContent("Folder", value: settings.folder)
                LabeledContent("Included by", value: settings.journal)
                LabeledContent("Method", value: settings.feed.words)
                LabeledContent("Units", value: settings.units.words)
                LabeledContent("From", value: settings.start)
                Button("Read Again from \(settings.start)") { self.run { try await self.desk.readAgain() } }
            } header: {
                Text("In These Books")
            } footer: {
                Text("Updates only rewrite the last two weeks. Reading again replaces every day since the start.")
            }
            Section {
                Button("Turn Off on This Device") { Task { await self.desk.turnOff() } }
                Button("Remove from These Books…", role: .destructive) { self.asks = .remove }
            } footer: {
                Text("Turning it off stops the reading and leaves your files alone.")
            }
        }
        .disabled(self.desk.work != nil)
    }

    private func paused(_ settings: HealthSettings, _ writer: String?) -> some View {
        Form {
            Section {
                if let work = desk.work {
                    HStack { ProgressView().padding(.trailing, 6); Text(work) }
                } else if let writer {
                    Button("Write from This Device Instead…") { self.asks = .takeOver(writer) }
                } else {
                    Button("Turn On") { self.run { try await self.desk.resume() } }
                }
            } header: {
                Text(writer.map { "\($0) writes Health data to these books." } ?? "Turned off on this device.").textCase(nil)
            } footer: {
                HealthElsewhere(desk: self.desk)
            }
            Section("In These Books") {
                LabeledContent("Folder", value: settings.folder)
                LabeledContent("Included by", value: settings.journal)
                LabeledContent("Method", value: settings.feed.words)
                LabeledContent("Units", value: settings.units.words)
                LabeledContent("From", value: settings.start)
            }
            Section {
                Button("Remove from These Books…", role: .destructive) { self.asks = .remove }
            }
        }
        .disabled(self.desk.work != nil)
    }
}

extension HealthUnits {
    var words: String { self == .us ? "Miles, °F" : "Kilometers, °C" }
}

extension HealthFeed {
    var words: String { self == .import ? "Import settled days" : "Include the CSV" }
}

/// A device writes to one set of books.
private struct HealthElsewhere: View {
    let desk: HealthDesk

    var body: some View {
        if let other = desk.elsewhere {
            Label("This device writes to \(other.name) now. Turning it on here stops that; the files there stay.",
                  systemImage: "exclamationmark.triangle")
        }
    }
}

/// The kinds of data under their headings. On its own a tick changes a list;
/// once set up, it takes effect at once.
private struct HealthDataPicker: View {
    let chosen: Set<String>
    /// The latest day of each; `nil` in setup, where nothing was read.
    var latest: [String: String]?
    let choose: ([String]) -> Void

    private var groups: [(name: String, types: [HealthDataType])] {
        HealthDesk.types.reduce(into: []) { groups, type in
            if groups.last?.name == type.group { groups[groups.count - 1].types.append(type) } else { groups.append((type.group, [type])) }
        }
    }

    var body: some View {
        ForEach(self.groups, id: \.name) { group in
            Section(group.name) {
                ForEach(group.types, id: \.id) { type in
                    Toggle(isOn: self.isOn(type.id)) {
                        Text(type.title)
                        if type.id == "workouts" { Text("With their energy, distance and heart rate") }
                        if let latest, self.chosen.contains(type.id) {
                            Text(latest[type.id].map { "Last: \($0)" } ?? "Nothing found. Check access in the Health app.")
                        }
                    }
                    // Nothing at all would be turning it off.
                    .disabled(latest != nil && self.chosen == [type.id])
                }
            }
        }
    }

    private func isOn(_ id: String) -> Binding<Bool> {
        Binding(get: { self.chosen.contains(id) }) { on in
            let after = on ? self.chosen.union([id]) : self.chosen.subtracting([id])
            self.choose(HealthDesk.types.map(\.id).filter(after.contains))
        }
    }
}

/// Everything is chosen before iOS asks for anything.
private struct HealthSetupForm: View {
    let desk: HealthDesk
    let journals: [String]
    let turnOn: (HealthSetup, Date) -> Void

    @State private var data = HealthDesk.types.filter(\.suggested).map(\.id)
    @State private var start = Calendar.current.date(byAdding: .year, value: -1, to: .now) ?? .now
    @State private var units: HealthUnits = Locale.current.measurementSystem == .us ? .us : .metric
    @State private var feed = HealthFeed.include
    @State private var folder = "health"
    @State private var journal = ""
    @State private var steps: Int? = 10_000
    @State private var exercise: Int? = 30
    @State private var plan: HealthPlan?
    @State private var problem: String?

    private var setup: HealthSetup {
        let goal = { (value: Int?, id: String) in self.data.contains(id) ? value.flatMap { UInt32(exactly: $0) } : nil }
        return HealthSetup(
            folder: self.folder, journal: self.journal.isEmpty ? self.journals.first ?? "" : self.journal, data: self.data, units: self.units,
            start: LogLine.iso(self.start), stepsGoal: goal(self.steps, "steps"), exerciseGoal: goal(self.exercise, "exercise"),
            writer: self.desk.name, feed: self.feed
        )
    }

    var body: some View {
        Form {
            Section {} footer: {
                VStack(alignment: .leading, spacing: 8) {
                    Text("Reporter can write your daily totals from Apple Health into these books, as a CSV file they include. "
                        + "You get trackers, streaks and a dashboard, today counted too.")
                    Text("The file is plain text in your books folder. Anyone who can read the folder can read it, "
                        + "and it goes wherever the folder goes: iCloud, backups, git.")
                }
                .font(.footnote)
            }
            HealthDataPicker(chosen: Set(self.data)) { self.data = $0 }
            Section {
                DatePicker("Start", selection: self.$start, in: ...Date.now, displayedComponents: .date)
                Picker("Units", selection: self.$units) {
                    ForEach([HealthUnits.us, .metric], id: \.self) { Text($0.words) }
                }
            } footer: {
                Text("Units can't be changed later.")
            }
            if self.data.contains("steps") || self.data.contains("exercise") {
                Section {
                    if self.data.contains("steps") { self.goal("Steps", self.$steps) }
                    if self.data.contains("exercise") { self.goal("Exercise minutes", self.$exercise) }
                } header: {
                    Text("Daily Goals")
                } footer: {
                    Text("Leave one empty for no goal.")
                }
            }
            Section {
                Picker("Method", selection: self.$feed) {
                    ForEach([HealthFeed.include, .import], id: \.self) { Text($0.words) }
                }
            } footer: {
                Text(self.feed == .include
                    ? "The books read the file itself, so today counts and moves as the day goes on. hledger 2 reads it too; "
                    + "hledger 1 can't open books that include a CSV file."
                    : "Ledgeline's sync on your computer imports each day once, two days later, when it is final. Today doesn't count.")
            }
            Section {
                LabeledContent("Folder") {
                    TextField("health", text: self.$folder)
                        .multilineTextAlignment(.trailing).textInputAutocapitalization(.never).autocorrectionDisabled()
                }
                if self.journals.count > 1 {
                    Picker("Included by", selection: self.$journal) {
                        ForEach(self.journals, id: \.self) { Text($0).tag($0 == self.journals.first ? "" : $0) }
                    }
                }
            } header: {
                Text("Where")
            } footer: {
                self.changes
            }
            Section {
                if let work = desk.work {
                    HStack { ProgressView().padding(.trailing, 6); Text(work) }
                } else {
                    Button("Turn On") { self.turnOn(self.setup, self.start) }.disabled(self.plan == nil || self.problem != nil)
                }
            } footer: {
                VStack(alignment: .leading, spacing: 8) {
                    HealthElsewhere(desk: self.desk)
                    Text("iOS asks next, for what you ticked and nothing else. If it asks how much data to share, "
                        + "All Recorded Data lets Reporter go back to your start date.")
                }
            }
        }
        .disabled(self.desk.work != nil)
        .task(id: self.setup) { await self.check() }
    }

    private func goal(_ title: String, _ value: Binding<Int?>) -> some View {
        LabeledContent(title) {
            TextField("None", value: value, format: .number).keyboardType(.numberPad).multilineTextAlignment(.trailing)
        }
    }

    /// Exactly what is about to be written.
    @ViewBuilder private var changes: some View {
        VStack(alignment: .leading, spacing: 8) {
            if let problem {
                Label(problem, systemImage: "exclamationmark.triangle").foregroundStyle(.red)
            } else if let plan {
                Text("Creates \(plan.creates.joined(separator: ", ")), one CSV a year, and adds this line to \(self.setup.journal):")
                Text(plan.include).monospaced()
                if let source = plan.source { Text("Adds a source to ledgeline.toml that watches \(source).") }
            }
        }
    }

    private func check() async {
        do {
            try await Task.sleep(for: .milliseconds(300))
            self.plan = try await self.desk.plan(self.setup)
            self.problem = nil
        } catch is CancellationError {
        } catch {
            self.problem = HealthDesk.words(error)
        }
    }
}
