// Ledgeline Timer's activation key as the Invoicer names it: `timer.hotkey`
// in ui-prefs.toml (`ctrl+alt+cmd+t`), shown as the Mac shows keys (`⌃⌥⌘T`).
// The same reading as the Timer's own (apple/timer/Sources/KeyCombo.swift):
// case, spaces and modifier order don't matter, `ctrl++` is the plus key's
// place (`=`), and at least one of ctrl, alt and cmd is needed. A key the
// Timer can't read is one it replaces with its default, so that is named.
// No runes, no DOM: tested in the node project.

/** The Timer's key when `timer.hotkey` is unset (invoicer-core's `TIMER_HOTKEY_DEFAULT`). */
export const DEFAULT_HOTKEY = "ctrl+alt+cmd+t";

/** Key names the Timer knows, with the symbol shown for those that have one (the rest show upper-cased). */
const SYMBOLS: Readonly<Record<string, string>> = {
    space: "Space",
    return: "↩",
    tab: "⇥",
    delete: "⌫",
    forwarddelete: "⌦",
    left: "←",
    right: "→",
    up: "↑",
    down: "↓",
    home: "↖",
    end: "↘",
    pageup: "⇞",
    pagedown: "⇟",
    ...Object.fromEntries(Array.from({length: 20}, (_, i) => [`f${i + 1}`, `F${i + 1}`])),
};
const PLAIN = new Set([..."abcdefghijklmnopqrstuvwxyz0123456789", ".", ",", "/", ";", "'", "[", "]", "\\", "-", "=", "`"]);

/** `text` as the Mac shows it (`⌃⌥⇧⌘` then the key), or null when the Timer couldn't read it. */
function shown(text: string): string | null {
    const parts = text
        .toLowerCase()
        .split("+")
        .map((p) => p.trim());
    if (text.endsWith("++")) parts.push("=");
    const key = parts.pop();
    if (key === undefined || !(key in SYMBOLS || PLAIN.has(key))) return null;
    const mods = {control: false, option: false, shift: false, command: false};
    for (const mod of parts) {
        if (mod === "") continue;
        if (mod === "ctrl" || mod === "control") mods.control = true;
        else if (mod === "alt" || mod === "opt" || mod === "option") mods.option = true;
        else if (mod === "shift") mods.shift = true;
        else if (mod === "cmd" || mod === "command") mods.command = true;
        else return null;
    }
    if (!mods.control && !mods.option && !mods.command) return null;
    const symbol = SYMBOLS[key] ?? key.toUpperCase();
    return `${mods.control ? "⌃" : ""}${mods.option ? "⌥" : ""}${mods.shift ? "⇧" : ""}${mods.command ? "⌘" : ""}${symbol}`;
}

/** The key that opens the Timer's panel from any app: `⌃⌥⌘T` for `ctrl+alt+cmd+t`, and for none (or one the Timer can't read). */
export function hotkeyText(saved: string | null): string {
    return (saved === null ? null : shown(saved)) ?? (shown(DEFAULT_HOTKEY) as string);
}
