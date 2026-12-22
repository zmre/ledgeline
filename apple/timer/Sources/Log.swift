import os

/// `log stream --predicate 'subsystem == "com.zmre.ledgeline.invoicer.timer"'`,
/// or run the binary with OS_ACTIVITY_DT_MODE=1 (`just timer` does) to see it
/// on stderr.
enum Log {
    static let app = Logger(subsystem: "com.zmre.ledgeline.invoicer.timer", category: "app")
}
