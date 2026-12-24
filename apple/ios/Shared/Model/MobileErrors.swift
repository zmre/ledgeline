/// `MobileError` (ledgeline-ffi's, carried by every app's bindings) in the
/// shell's terms.
extension EngineOpenError {
    init(_ error: MobileError) {
        self = switch error {
        case let .NotDownloaded(paths): .notDownloaded(paths)
        case let .NeedsFolder(message): .needsFolder(message)
        case let .NeedsLocate(items, message): .needsLocate(items, message)
        case let .Open(message), let .Internal(message), let .InvalidRequest(message): .failed(message)
        }
    }
}

extension EngineRefresh.Outcome {
    init(_ outcome: RefreshOutcome) {
        self = switch outcome {
        case .unchanged: .unchanged
        case .reloaded: .reloaded
        case .pending: .pending
        case .failed: .failed
        }
    }
}
