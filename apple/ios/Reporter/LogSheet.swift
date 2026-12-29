import SwiftUI

/// Logging, native so the keyboard is up at once: favourites as large
/// buttons, an input that fits what was picked, or a typed line.
struct LogSheet: View {
    @Bindable var desk: LogDesk
    /// The books logged into, and why they aren't open, if they aren't.
    let books: String
    let isOpen: Bool
    let openProblem: String?
    /// The web page's form, for several rows or a template.
    let fullEntry: (TrackClient.Slot?) -> Void
    /// Asks for Face ID again; `nil` while there is no cover to lift.
    let unlock: (() -> Void)?
    @Environment(\.scenePhase) private var scenePhase

    private enum Field: Hashable { case line, number, minutes, note }
    private static let lineID = "line"
    @FocusState private var focus: Field?
    /// Room for a tracker's name, at any text size.
    @ScaledMetric private var favouriteWidth: CGFloat = 150
    /// The number's selection: all of a value filled in, so typing replaces it.
    @State private var numberSelection: TextSelection?

    var body: some View {
        NavigationStack {
            if self.desk.access == .locked { self.lockedOut } else { self.form }
        }
        .presentationDetents([.medium, .large])
        .task(id: self.desk.request) { await self.desk.readBack() }
        .interactiveDismissDisabled(self.desk.busy)
        // The app switcher's snapshot: the shell's cover is under the sheet.
        .overlay {
            if self.scenePhase != .active { Color(uiColor: .systemBackground).ignoresSafeArea() }
        }
    }

    /// The books' name only: the list shows that much.
    private var lockedOut: some View {
        ContentUnavailableView {
            Label("\(self.books) Is Locked", systemImage: "lock")
        } description: {
            Text("Unlock to log into it.")
        } actions: {
            if let unlock { Button("Unlock", action: unlock).buttonStyle(.borderedProminent) }
        }
        .toolbar {
            ToolbarItem(placement: .cancellationAction) {
                Button("Cancel", systemImage: "xmark") { self.desk.isShown = false }
            }
        }
    }

    private var form: some View {
        ScrollViewReader { scroll in
            Form {
                if let openProblem {
                    Label(openProblem, systemImage: "lock.trianglebadge.exclamationmark")
                }
                if let pick = desk.pick {
                    self.input(pick)
                    self.questions
                    self.when
                    if pick.tracker != .check || !self.desk.note.isEmpty { self.noteField }
                    self.writes
                } else {
                    self.favourites
                    self.typedLine
                    self.questions
                    self.writes
                    self.when
                }
            }
            // Under the favourites the answer would be behind the keyboard.
            .onChange(of: self.answersLine) { _, answers in
                if answers { withAnimation { scroll.scrollTo(Self.lineID, anchor: .top) } }
            }
        }
        .navigationTitle(self.desk.pick.map(self.desk.label) ?? "Log")
        .navigationSubtitle(self.books)
        .navigationBarTitleDisplayMode(.inline)
        .toolbar { self.toolbar }
        // Asked for on a favourite, or on the line: the keyboard is up at once.
        .onAppear { self.focusInput() }
        .onChange(of: self.desk.pick) { self.focusInput() }
        .onChange(of: self.focus) { self.selectNumber() }
        .onChange(of: self.desk.filledIn) { self.selectNumber() }
    }

    private func selectNumber() {
        let number = self.desk.number
        guard self.focus == .number, !number.isEmpty else { return }
        self.numberSelection = TextSelection(range: number.startIndex ..< number.endIndex)
    }

    private func focusInput() {
        guard let pick = desk.pick else {
            self.focus = .line
            return
        }
        self.focus = pick.tracker == .check || !self.scale(pick).isEmpty ? nil : .number
    }

    private func scale(_ pick: TrackClient.Slot) -> [Int] {
        pick.tracker == .score ? LogLine.scale(self.desk.tracker?.scale) : []
    }

    // MARK: Favourites and the line

    @ViewBuilder
    private var favourites: some View {
        if !self.desk.slots.isEmpty {
            Section {
                LazyVGrid(columns: [GridItem(.adaptive(minimum: self.favouriteWidth), spacing: 8)], spacing: 8) {
                    ForEach(self.desk.slots.filter { !$0.missing }) { slot in
                        Button { self.choose(slot) } label: {
                            Label(self.desk.label(slot), systemImage: Self.symbol(slot))
                                .lineLimit(2)
                                .minimumScaleFactor(0.8)
                                .frame(maxWidth: .infinity, minHeight: 40, alignment: .leading)
                        }
                        .buttonStyle(.bordered)
                        .tint(slot.isPinned ? .accentColor : .secondary)
                        .disabled(self.desk.busy)
                        .accessibilityHint(slot.tracker == .check ? "Logs it" : "")
                    }
                }
                .listRowInsets(EdgeInsets(top: 8, leading: 8, bottom: 8, trailing: 8))
            }
        } else if !self.isOpen, self.openProblem == nil {
            ProgressView("Opening \(self.books)…")
        }
    }

    /// A check is done with the one tap, unless it is done already: then Log
    /// adds another. A template is the web form's.
    private func choose(_ slot: TrackClient.Slot) {
        if slot.template != nil {
            self.fullEntry(slot)
            return
        }
        let again = self.desk.isDone(slot)
        self.desk.pick = slot
        if slot.tracker == .check, !again { Task { await self.desk.log() } }
    }

    private static func symbol(_ slot: TrackClient.Slot) -> String {
        if slot.template != nil { return "list.bullet.rectangle" }
        return switch slot.tracker {
        case .check: "checkmark.circle"
        case .sum: "plus.circle"
        case .level: "chart.line.flattrend.xyaxis"
        case .duration: "timer"
        case .score: "star"
        case .money, nil: "banknote"
        }
    }

    private var typedLine: some View {
        Section {
            TextField("3.1 run, or $5 coffee", text: self.$desk.typed)
                .id(Self.lineID)
                .focused(self.$focus, equals: .line)
                .textInputAutocapitalization(.never)
                .autocorrectionDisabled()
                .submitLabel(.done)
                .onSubmit { Task { await self.desk.log() } }
                .accessibilityLabel("Entry")
        } footer: {
            Text("A number and a tracker, or an amount and an account. Add a day (yesterday, mon) or a note after ;")
        }
    }

    // MARK: Inputs

    @ViewBuilder
    private func input(_ pick: TrackClient.Slot) -> some View {
        let scale = self.scale(pick)
        Section {
            switch pick.tracker {
            case .check:
                if self.desk.isDone(pick) {
                    Label("Already checked off. Log adds another.", systemImage: "checkmark.circle.fill")
                } else {
                    Label("Tap Log to check it off.", systemImage: "circle")
                }
            case .score where !scale.isEmpty:
                HStack {
                    ForEach(scale, id: \.self) { score in
                        Button("\(score)") { self.desk.number = "\(score)" }
                            .frame(maxWidth: .infinity, minHeight: 44)
                            .background(
                                self.desk.number == "\(score)" ? AnyShapeStyle(.tint) : AnyShapeStyle(.quaternary),
                                in: .rect(cornerRadius: 10)
                            )
                            .foregroundStyle(self.desk.number == "\(score)" ? AnyShapeStyle(.white) : AnyShapeStyle(.primary))
                            .accessibilityAddTraits(self.desk.number == "\(score)" ? .isSelected : [])
                    }
                }
                .buttonStyle(.plain)
            case .duration:
                self.duration
            case .level:
                HStack {
                    self.step("Less", "minus", up: false)
                    self.value(pick).multilineTextAlignment(.center)
                    self.step("More", "plus", up: true)
                }
            default:
                self.value(pick)
            }
        }
    }

    private func value(_ pick: TrackClient.Slot) -> some View {
        LabeledContent {
            Text(self.desk.tracker?.unit ?? pick.commodity ?? "")
        } label: {
            TextField("0", text: self.$desk.number, selection: self.$numberSelection)
                .keyboardType(.decimalPad)
                .focused(self.$focus, equals: .number)
                .font(.title.monospacedDigit())
                .accessibilityLabel(self.desk.label(pick))
        }
    }

    private func step(_ label: String, _ symbol: String, up: Bool) -> some View {
        Button(label, systemImage: symbol) {
            if let next = LogLine.stepped(self.desk.number, up: up) { self.desk.number = next }
        }
        .labelStyle(.iconOnly)
        .buttonStyle(.bordered)
        .buttonRepeatBehavior(.enabled)
        .disabled(LogLine.stepped(self.desk.number, up: up) == nil)
    }

    @ViewBuilder
    private var duration: some View {
        Picker("How", selection: self.$desk.usesClock) {
            Text("Time spent").tag(false)
            Text("Start and end").tag(true)
        }
        .pickerStyle(.segmented)
        if self.desk.usesClock {
            DatePicker("Start", selection: self.$desk.start, displayedComponents: .hourAndMinute)
            DatePicker("End", selection: self.$desk.end, displayedComponents: .hourAndMinute)
        } else {
            HStack {
                TextField("0", text: self.$desk.number)
                    .focused(self.$focus, equals: .number)
                    .accessibilityLabel("Hours")
                Text("h").foregroundStyle(.secondary)
                TextField("0", text: self.$desk.minutes)
                    .focused(self.$focus, equals: .minutes)
                    .accessibilityLabel("Minutes")
                Text("m").foregroundStyle(.secondary)
            }
            .keyboardType(.decimalPad)
            .font(.title.monospacedDigit())
        }
    }

    private var noteField: some View {
        Section {
            TextField("Note", text: self.$desk.note)
                .focused(self.$focus, equals: .note)
        }
    }

    private var when: some View {
        Section {
            DatePicker("Day", selection: self.$desk.date, in: ...Date.now, displayedComponents: .date)
            if Calendar.current.isDateInToday(self.desk.date) {
                Button("Yesterday") {
                    self.desk.date = Calendar.current.date(byAdding: .day, value: -1, to: .now) ?? .now
                }
            } else {
                Button("Today") { self.desk.date = .now }
            }
        }
    }

    // MARK: What it writes

    /// There is something to read below the typed line.
    private var answersLine: Bool {
        self.desk.pick == nil
            && (self.desk.ask != nil || !self.desk.which.isEmpty || self.desk.problem != nil || self.desk.isPreviewed)
    }

    @ViewBuilder
    private var questions: some View {
        if let ask = desk.ask {
            Section("Which \u{201C}\(ask.word)\u{201D}?") {
                ForEach(ask.candidates, id: \.self) { account in
                    Button(account) { self.desk.choose(account) }
                }
            }
        }
        if !self.desk.which.isEmpty {
            Section("Which journal?") {
                ForEach(self.desk.which, id: \.journal) { place in
                    Button(place.name) { self.desk.choose(place) }
                }
            }
        }
    }

    @ViewBuilder
    private var writes: some View {
        if let problem = desk.problem {
            Label(problem, systemImage: "exclamationmark.triangle").foregroundStyle(.red)
        } else if self.desk.isPreviewed, let preview = desk.preview {
            Section(preview.place.map { "Writes in \($0)" } ?? "Writes") {
                if let text = preview.text {
                    Text(text.trimmingCharacters(in: .newlines)).font(.footnote.monospaced())
                } else {
                    Text("\(preview.what) on \(preview.date)")
                }
            }
        }
    }

    @ToolbarContentBuilder
    private var toolbar: some ToolbarContent {
        ToolbarItem(placement: .cancellationAction) {
            if self.desk.pick == nil {
                Button("Cancel", systemImage: "xmark") { self.desk.isShown = false }
            } else {
                Button("Favourites", systemImage: "chevron.backward") { self.desk.pick = nil }
            }
        }
        ToolbarItem(placement: .confirmationAction) {
            if self.desk.busy {
                ProgressView()
            } else {
                Button("Log") { Task { await self.desk.log() } }
                    .buttonStyle(.glassProminent)
                    .disabled(!self.desk.canLog)
            }
        }
        ToolbarItem(placement: .secondaryAction) {
            Button("Log and Add Another", systemImage: "plus.square.on.square") {
                Task { await self.desk.log(another: true) }
            }
            .disabled(!self.desk.canLog)
        }
        ToolbarItem(placement: .secondaryAction) {
            Button("Full Entry…", systemImage: "list.bullet.rectangle") { self.fullEntry(nil) }
                .disabled(!self.isOpen)
        }
    }
}

/// "Logged 3.1 run", with Undo, for a few seconds after the sheet closes.
struct LoggedNotice: View {
    let desk: LogDesk

    var body: some View {
        if let done = desk.done, !self.desk.isShown {
            HStack(spacing: 12) {
                if let failed = done.failed {
                    Label(failed, systemImage: "exclamationmark.triangle")
                } else {
                    Label("Logged \(done.what)", systemImage: "checkmark")
                    if done.undo != nil {
                        Button("Undo") { Task { await self.desk.undo() } }.bold()
                    }
                }
            }
            .font(.callout)
            .padding(.horizontal, 16)
            .padding(.vertical, 12)
            .glassEffect()
            .padding(.bottom, 24)
            .padding(.horizontal)
            .transition(.move(edge: .bottom).combined(with: .opacity))
            // It comes and goes by itself, so VoiceOver has to be told.
            .onChange(of: done, initial: true) { _, done in
                let logged = "Logged \(done.what)" + (done.undo == nil ? "" : ". Undo is at the bottom of the screen.")
                AccessibilityNotification.Announcement(done.failed ?? logged).post()
            }
        }
    }
}
