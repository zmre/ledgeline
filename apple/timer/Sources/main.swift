// Ledgeline Timer: the Invoicer's menu bar timer. Plain AppKit; LSUIElement
// (no Dock icon) comes from Info.plist.
import AppKit

let app = NSApplication.shared
let delegate = AppDelegate()
app.delegate = delegate
app.run()
