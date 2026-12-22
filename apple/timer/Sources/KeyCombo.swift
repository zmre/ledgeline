import AppKit
import Carbon.HIToolbox

/// A global key: modifiers plus one key, by its virtual key code.
///
/// Stored as text in `timer.hotkey`, modifiers first in a fixed order and
/// joined by `+`: `ctrl+alt+cmd+t`, `ctrl+shift+f5`. Shown as `⌃⌥⌘T`. Key
/// codes are positions on the keyboard (Carbon hotkeys work that way), named
/// after the ANSI layout, so the text reads the same on every Mac.
struct KeyCombo: Equatable, Sendable {
    var keyCode: UInt32
    var control: Bool
    var option: Bool
    var shift: Bool
    var command: Bool

    init(keyCode: UInt32, control: Bool, option: Bool, shift: Bool, command: Bool) {
        self.keyCode = keyCode
        self.control = control
        self.option = option
        self.shift = shift
        self.command = command
    }

    static let defaultActivation = KeyCombo(keyCode: UInt32(kVK_ANSI_T), control: true, option: true, shift: false, command: true)

    /// ⌃⌥⌘ plus a key: the direct keys.
    static func hyper(_ keyCode: Int) -> KeyCombo {
        KeyCombo(keyCode: UInt32(keyCode), control: true, option: true, shift: false, command: true)
    }

    // MARK: Text

    /// Parses `ctrl+alt+cmd+t`. Case and modifier order don't matter; at
    /// least one of ctrl, alt and cmd is required (shift alone would take an
    /// ordinary character from every app).
    init?(text: String) {
        var parts = text.lowercased().split(separator: "+").map { $0.trimmingCharacters(in: .whitespaces) }
        // "ctrl++" names the plus key's position (`=`); allow it as "plus".
        if text.hasSuffix("++") { parts.append("=") }
        guard let keyName = parts.popLast(), let code = Self.codes[keyName] else { return nil }
        var combo = KeyCombo(keyCode: code, control: false, option: false, shift: false, command: false)
        for modifier in parts where !modifier.isEmpty {
            switch modifier {
            case "ctrl", "control": combo.control = true
            case "alt", "opt", "option": combo.option = true
            case "shift": combo.shift = true
            case "cmd", "command": combo.command = true
            default: return nil
            }
        }
        guard combo.control || combo.option || combo.command else { return nil }
        self = combo
    }

    /// The activation key `timer.hotkey` names: that key, else the default,
    /// with the warning to show and log when it names none.
    static func activation(_ setting: String) -> (combo: KeyCombo, warning: String?) {
        if let combo = KeyCombo(text: setting) { return (combo, nil) }
        return (.defaultActivation, "“\(setting)” isn't a key this app understands; using \(defaultActivation.display).")
    }

    var text: String {
        var parts: [String] = []
        if control { parts.append("ctrl") }
        if option { parts.append("alt") }
        if shift { parts.append("shift") }
        if command { parts.append("cmd") }
        parts.append(Self.names[keyCode] ?? "key\(keyCode)")
        return parts.joined(separator: "+")
    }

    /// `⌃⌥⌘T`, in Apple's modifier order.
    var display: String {
        var result = ""
        if control { result += "⌃" }
        if option { result += "⌥" }
        if shift { result += "⇧" }
        if command { result += "⌘" }
        return result + (Self.symbols[keyCode] ?? (Self.names[keyCode] ?? "?").uppercased())
    }

    // MARK: Events and Carbon

    /// The combination a key-down makes, for the recorder; nil without ctrl,
    /// alt or cmd, or for a key that has no name here.
    init?(event: NSEvent) {
        let flags = event.modifierFlags.intersection(.deviceIndependentFlagsMask)
        let combo = KeyCombo(
            keyCode: UInt32(event.keyCode),
            control: flags.contains(.control),
            option: flags.contains(.option),
            shift: flags.contains(.shift),
            command: flags.contains(.command)
        )
        guard combo.control || combo.option || combo.command, Self.names[combo.keyCode] != nil else { return nil }
        self = combo
    }

    var carbonModifiers: UInt32 {
        var result = 0
        if control { result |= controlKey }
        if option { result |= optionKey }
        if shift { result |= shiftKey }
        if command { result |= cmdKey }
        return UInt32(result)
    }

    /// Whether macOS itself has this combination switched on as one of its
    /// own shortcuts (Spotlight, screenshots, Mission Control…). The only
    /// clash that can be known: another app's hotkey and ours would both fire.
    var isSystemShortcut: Bool {
        var unmanaged: Unmanaged<CFArray>?
        guard CopySymbolicHotKeys(&unmanaged) == noErr, let list = unmanaged?.takeRetainedValue() as? [[String: Any]] else {
            return false
        }
        let wanted = carbonModifiers
        let mask = UInt32(controlKey | optionKey | shiftKey | cmdKey)
        return list.contains { entry in
            guard (entry[kHISymbolicHotKeyEnabled as String] as? Bool) == true,
                  let code = (entry[kHISymbolicHotKeyCode as String] as? NSNumber)?.uint32Value,
                  let modifiers = (entry[kHISymbolicHotKeyModifiers as String] as? NSNumber)?.uint32Value
            else { return false }
            return code == keyCode && (modifiers & mask) == wanted
        }
    }

    // MARK: Key names

    private static let table: [(String, Int, String?)] = [
        ("a", kVK_ANSI_A, nil), ("b", kVK_ANSI_B, nil), ("c", kVK_ANSI_C, nil), ("d", kVK_ANSI_D, nil),
        ("e", kVK_ANSI_E, nil), ("f", kVK_ANSI_F, nil), ("g", kVK_ANSI_G, nil), ("h", kVK_ANSI_H, nil),
        ("i", kVK_ANSI_I, nil), ("j", kVK_ANSI_J, nil), ("k", kVK_ANSI_K, nil), ("l", kVK_ANSI_L, nil),
        ("m", kVK_ANSI_M, nil), ("n", kVK_ANSI_N, nil), ("o", kVK_ANSI_O, nil), ("p", kVK_ANSI_P, nil),
        ("q", kVK_ANSI_Q, nil), ("r", kVK_ANSI_R, nil), ("s", kVK_ANSI_S, nil), ("t", kVK_ANSI_T, nil),
        ("u", kVK_ANSI_U, nil), ("v", kVK_ANSI_V, nil), ("w", kVK_ANSI_W, nil), ("x", kVK_ANSI_X, nil),
        ("y", kVK_ANSI_Y, nil), ("z", kVK_ANSI_Z, nil),
        ("0", kVK_ANSI_0, nil), ("1", kVK_ANSI_1, nil), ("2", kVK_ANSI_2, nil), ("3", kVK_ANSI_3, nil),
        ("4", kVK_ANSI_4, nil), ("5", kVK_ANSI_5, nil), ("6", kVK_ANSI_6, nil), ("7", kVK_ANSI_7, nil),
        ("8", kVK_ANSI_8, nil), ("9", kVK_ANSI_9, nil),
        (".", kVK_ANSI_Period, nil), (",", kVK_ANSI_Comma, nil), ("/", kVK_ANSI_Slash, nil),
        (";", kVK_ANSI_Semicolon, nil), ("'", kVK_ANSI_Quote, nil), ("[", kVK_ANSI_LeftBracket, nil),
        ("]", kVK_ANSI_RightBracket, nil), ("\\", kVK_ANSI_Backslash, nil), ("-", kVK_ANSI_Minus, nil),
        ("=", kVK_ANSI_Equal, nil), ("`", kVK_ANSI_Grave, nil),
        ("space", kVK_Space, "Space"), ("return", kVK_Return, "↩"), ("tab", kVK_Tab, "⇥"),
        ("delete", kVK_Delete, "⌫"), ("forwarddelete", kVK_ForwardDelete, "⌦"),
        ("left", kVK_LeftArrow, "←"), ("right", kVK_RightArrow, "→"), ("up", kVK_UpArrow, "↑"),
        ("down", kVK_DownArrow, "↓"), ("home", kVK_Home, "↖"), ("end", kVK_End, "↘"),
        ("pageup", kVK_PageUp, "⇞"), ("pagedown", kVK_PageDown, "⇟"),
        ("f1", kVK_F1, "F1"), ("f2", kVK_F2, "F2"), ("f3", kVK_F3, "F3"), ("f4", kVK_F4, "F4"),
        ("f5", kVK_F5, "F5"), ("f6", kVK_F6, "F6"), ("f7", kVK_F7, "F7"), ("f8", kVK_F8, "F8"),
        ("f9", kVK_F9, "F9"), ("f10", kVK_F10, "F10"), ("f11", kVK_F11, "F11"), ("f12", kVK_F12, "F12"),
        ("f13", kVK_F13, "F13"), ("f14", kVK_F14, "F14"), ("f15", kVK_F15, "F15"), ("f16", kVK_F16, "F16"),
        ("f17", kVK_F17, "F17"), ("f18", kVK_F18, "F18"), ("f19", kVK_F19, "F19"), ("f20", kVK_F20, "F20"),
    ]
    private static let codes: [String: UInt32] = Dictionary(uniqueKeysWithValues: table.map { ($0.0, UInt32($0.1)) })
    private static let names: [UInt32: String] = Dictionary(uniqueKeysWithValues: table.map { (UInt32($0.1), $0.0) })
    private static let symbols: [UInt32: String] = Dictionary(
        uniqueKeysWithValues: table.compactMap { entry in entry.2.map { (UInt32(entry.1), $0) } }
    )
}
