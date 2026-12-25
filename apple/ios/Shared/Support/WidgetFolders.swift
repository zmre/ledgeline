import Foundation

/// Where Reporter's widgets find their numbers: a folder of small files for
/// each books, in the App Group. Reporter writes and draws them; every app that
/// shows the books list can take them away. In the widget extension and in
/// LedgelineTests too, so Foundation only.
struct WidgetFolders {
    let root: URL

    init(root: URL) {
        self.root = root
    }

    /// `nil` in a build without the group.
    init?(group: String) {
        guard let container = FileManager.default.containerURL(forSecurityApplicationGroupIdentifier: group) else { return nil }
        self.root = container.appending(path: "Library/Application Support/Reporter/Widgets", directoryHint: .isDirectory)
    }

    func folder(_ books: UUID) -> URL {
        self.root.appending(path: books.uuidString, directoryHint: .isDirectory)
    }

    /// The ids that have a folder, whatever is in it.
    var ids: [UUID] {
        let names = (try? FileManager.default.contentsOfDirectory(atPath: self.root.path(percentEncoded: false))) ?? []
        return names.compactMap(UUID.init(uuidString:))
    }

    /// Deletes the files of every books that aren't `allowed`, and says whose
    /// couldn't be. The empty folder stays: only Reporter can have iOS redraw
    /// its widgets, and a folder of books that aren't allowed tells it to.
    @discardableResult
    func empty(except allowed: Set<UUID>) -> [UUID] {
        self.ids.filter { !allowed.contains($0) }.filter { id in
            let files = (try? FileManager.default.contentsOfDirectory(at: self.folder(id), includingPropertiesForKeys: nil)) ?? []
            // Each is tried, whatever happened to the one before.
            return files.filter { (try? FileManager.default.removeItem(at: $0)) == nil }.isEmpty == false
        }
    }
}
