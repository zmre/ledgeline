import Foundation

enum AccountNames {
    /// Each account by as few of its last parts as tell it from the others:
    /// `body weight` beside `bench weight`, else just `weight`.
    static func short(_ accounts: [String]) -> [String: String] {
        // An empty part (`a::b`) counts: without it two accounts would be one.
        let all = Set(accounts).map { $0.split(separator: ":", omittingEmptySubsequences: false).map(String.init) }
        return Dictionary(uniqueKeysWithValues: all.map { parts in
            let count = (1 ... max(parts.count, 1)).first { count in
                all.count { $0.suffix(count) == parts.suffix(count) } == 1
            }
            return (parts.joined(separator: ":"), parts.suffix(count ?? parts.count).joined(separator: " "))
        })
    }
}
