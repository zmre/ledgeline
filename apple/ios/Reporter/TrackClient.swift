import Foundation

/// Track's routes (reporter/crates/ledgeline-reporter/src/app/track), asked
/// in-process through the open books' engine: the same ones the web page
/// uses, so there is one parser and one way to write an entry.
struct TrackClient: Sendable {
    let engine: any Engine
    let origin: URL

    /// A quick-log favourite: a tracker, a money pair (`from`), or an entry
    /// template by name.
    struct Slot: Codable, Identifiable, Hashable {
        /// Its digit on the desktop: 1–9, then 0.
        let key: Int
        let kind: String
        let account: String
        let from: String?
        let commodity: String?
        let template: String?
        /// `TrackerKind`; `nil` for a pair, a template, or an account gone.
        let trackerKind: String?
        let missing: Bool
        /// The journal it is in, and what to call that one when another has
        /// the same account.
        var journal: String?
        var place: String?

        var id: Int { self.key }
        var isPinned: Bool { self.kind == "pinned" }
        var tracker: TrackerKind? { self.trackerKind.flatMap(TrackerKind.init(rawValue:)) }

        func matches(_ target: LogTarget) -> Bool {
            switch target {
            case let .slot(key): self.key == key
            case let .account(account, from, journal):
                self.account == account && self.from == from && self.template == nil
                    && (journal == nil || self.journal == nil || self.journal == journal)
            }
        }

        /// What a button calls it, beside the others in `slots`.
        func label(among slots: [Slot]) -> String {
            if let template { return template }
            let names = AccountNames.short(slots.flatMap { [$0.account, $0.from].compactMap(\.self) } + [self.account])
            let to = names[self.account] ?? self.account
            let what = self.from.map { "\(names[$0] ?? $0) → \(to)" } ?? to
            return self.place.map { "\($0) \(what)" } ?? what
        }
    }

    /// What an input needs to know of a tracker.
    struct Tracker: Decodable {
        struct Card: Decodable {
            /// A level's latest reading, a bare number (`last` is its date).
            let value: String?
            /// The last seven days, oldest first.
            let days: [Day]?
        }

        struct Day: Decodable {
            let date: String
            let done: Bool
        }

        let journal: String
        let account: String
        let kind: String
        let unit: String?
        let scale: String?
        let card: Card?
    }

    struct Pick: Encodable {
        let account: String
        let from: String?
        let commodity: String?
        /// Only this journal is asked.
        let journal: String?
    }

    /// One of the journals a line could go to.
    struct Place: Decodable, Equatable {
        let journal: String
        let name: String
    }

    struct Preview: Decodable, Equatable {
        /// `tracker` or `money`.
        let type: String
        let tracker: String?
        /// What to call the journal it goes to, when there are several.
        let place: String?
        let value: String?
        let date: String
        let amount: String?
        let to: String?
        /// Money: the transaction exactly as it will be written.
        let text: String?

        var what: String {
            self.type == "money"
                ? "\(self.amount ?? "") \(LogLine.leaf(self.to ?? ""))"
                : [self.value, self.tracker.map(LogLine.leaf)].compactMap(\.self).joined(separator: " ")
        }
    }

    /// A money word that names several accounts.
    struct Ask: Decodable, Equatable {
        let word: String
        let candidates: [String]
    }

    struct Logged: Decodable {
        let file: String
        let undo: String?
    }

    struct Answer: Decodable {
        let preview: Preview?
        let ask: Ask?
        /// Several journals can take the line.
        let which: [Place]?
        let logged: Logged?
    }

    /// The server's own sentence for a refusal.
    struct Refused: LocalizedError {
        let message: String
        var errorDescription: String? { self.message }
    }

    func slots() async throws -> [Slot] {
        struct Body: Decodable { let slots: [Slot] }
        return try await self.ask("GET", "/api/track/favourites", as: Body.self).slots
    }

    func trackers() async throws -> [Tracker] {
        struct Body: Decodable { let trackers: [Tracker] }
        return try await self.ask("GET", "/api/track?today=\(SampleBooks.localToday())", as: Body.self).trackers
    }

    /// Reads `line` back; with `log`, writes it.
    /// `journal`: the one chosen, when several could take the line.
    func quick(line: String, date: String, pick: Pick?, journal: String? = nil, log: Bool) async throws -> Answer {
        struct Body: Encodable {
            let line: String
            let today: String
            let date: String
            let pick: Pick?
            let journal: String?
            let log: Bool
        }
        let body = Body(line: line, today: SampleBooks.localToday(), date: date, pick: pick, journal: journal, log: log)
        return try await self.ask("POST", "/api/track/quick", body: JSONEncoder().encode(body), as: Answer.self)
    }

    func undo(_ token: String) async throws {
        struct Done: Decodable { let file: String }
        _ = try await self.ask("POST", "/api/track/undo", body: JSONEncoder().encode(["undo": token]), as: Done.self)
    }

    private func ask<T: Decodable>(_ method: String, _ path: String, body: Data = Data(), as _: T.Type) async throws -> T {
        guard let url = URL(string: path, relativeTo: self.origin) else { throw URLError(.badURL) }
        var headers = [Header(name: "Accept", value: "application/json")]
        if !body.isEmpty { headers.append(Header(name: "Content-Type", value: "application/json")) }
        let response = try await self.engine.handle(
            method: method, url: url.absoluteString, headers: headers, body: body
        )
        var data = Data()
        while let chunk = try await response.nextChunk() {
            data.append(chunk)
        }
        guard (200 ..< 300).contains(response.status()) else {
            let said = try? JSONDecoder().decode([String: String].self, from: data)["error"]
            throw Refused(message: said ?? "The books answered with an error (\(response.status())).")
        }
        return try JSONDecoder().decode(T.self, from: data)
    }
}
