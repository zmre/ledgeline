import Foundation

// What something outside the page asks Reporter for: a link, the icon's
// quick actions. Foundation only: LedgelineTests compiles this file directly.

/// What to log, asked for from outside.
enum LogTarget: Equatable {
    /// A favourite by the desktop's slot key (1–9, 0): whatever is there now.
    case slot(Int)
    /// A tracker, or money `from` one account: the same one always, for a
    /// button that carries its name.
    /// `journal`: the one it is in, where several have the account.
    case account(String, from: String?, journal: String?)
}

/// One request, however it came.
enum AppRequest: Equatable {
    /// The log sheet, on something to log or not.
    case log(LogTarget?)
    /// A report by its path in the books, or the last one shown.
    case report(path: String?)
    case metrics

    /// `<scheme>://log?slot=2`, `<scheme>://log?account=body:weight`, `<scheme>://metrics`,
    /// `<scheme>://open?report=reports/fitness.md`. `nil` for any other link
    /// (`open?books=…` with no report is the shell's). A link never writes: it
    /// opens the sheet, or shows a page.
    init?(link: URL, scheme: String) {
        guard link.scheme?.lowercased() == scheme.lowercased() else { return nil }
        let items = URLComponents(url: link, resolvingAgainstBaseURL: false)?.queryItems ?? []
        let value = { (name: String) in items.first { $0.name == name }?.value }
        switch link.host()?.lowercased() {
        case "log":
            if let account = value("account"), !account.isEmpty {
                self = .log(.account(account, from: value("from"), journal: value("journal")))
            } else {
                self = .log(value("slot").flatMap(Int.init).flatMap { (0 ... 9).contains($0) ? .slot($0) : nil })
            }
        case "metrics":
            self = .metrics
        case "open":
            let report = value("report").flatMap { $0.isEmpty ? nil : $0 }
            guard value("books") == nil || report != nil else { return nil }
            self = .report(path: report)
        default:
            return nil
        }
    }

    /// The books a link names (a widget's always does); `nil` for the ones a
    /// request that names none is for.
    static func books(in link: URL) -> UUID? {
        URLComponents(url: link, resolvingAgainstBaseURL: false)?.queryItems?
            .first { $0.name == "books" }?.value.flatMap(UUID.init(uuidString:))
    }

    /// The link that asks for this: how a quick action and a widget carry it.
    func link(scheme: String, books: UUID? = nil) -> URL {
        var parts = URLComponents()
        parts.scheme = scheme
        switch self {
        case let .log(target):
            parts.host = "log"
            parts.queryItems = switch target {
            case nil: nil
            case let .slot(key)?: [URLQueryItem(name: "slot", value: String(key))]
            case let .account(account, from, journal)?:
                [("account", account), ("from", from), ("journal", journal)].compactMap { name, value in
                    value.map { URLQueryItem(name: name, value: $0) }
                }
            }
        case let .report(path):
            parts.host = "open"
            parts.queryItems = path.map { [URLQueryItem(name: "report", value: $0)] }
        case .metrics:
            parts.host = "metrics"
        }
        if let books { parts.queryItems = (parts.queryItems ?? []) + [URLQueryItem(name: "books", value: books.uuidString)] }
        return parts.url!
    }

    /// The SPA's page for it; `nil` for the sheet, and for the last report,
    /// which the SPA finds by itself.
    var page: String? {
        switch self {
        case .log, .report(path: nil):
            nil
        case .metrics:
            "/app/?tab=metrics"
        case let .report(path?):
            pageURL("/app/", ["tab": "reports", "report": path])
        }
    }
}

private func pageURL(_ path: String, _ items: KeyValuePairs<String, String>) -> String {
    var parts = URLComponents()
    parts.path = path
    parts.queryItems = items.map { URLQueryItem(name: $0.key, value: $0.value) }
    // `+` is a space to URLSearchParams.
    parts.percentEncodedQuery = parts.percentEncodedQuery?.replacingOccurrences(of: "+", with: "%2B")
    return parts.string ?? path
}
