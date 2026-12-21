// The Timer's activation key as the Invoicer names it: the Mac's symbols,
// read the way the Timer reads `timer.hotkey`, its default when there's none
// or the Timer couldn't read it.
import {describe, expect, it} from "vitest";
import {DEFAULT_HOTKEY, hotkeyText} from "./hotkey.js";

describe("UNIT the Timer's activation key", () => {
    it("names the default when none is saved", () => {
        expect(DEFAULT_HOTKEY).toBe("ctrl+alt+cmd+t");
        expect(hotkeyText(null)).toBe("⌃⌥⌘T");
        expect(hotkeyText("ctrl+alt+cmd+t")).toBe("⌃⌥⌘T");
    });

    it("names a recorded key in the Mac's modifier order, its key's symbol after", () => {
        expect(hotkeyText("ctrl+shift+cmd+space")).toBe("⌃⇧⌘Space");
        expect(hotkeyText("cmd+alt+ctrl+k")).toBe("⌃⌥⌘K");
        expect(hotkeyText("alt+left")).toBe("⌥←");
        expect(hotkeyText("ctrl+alt+f5")).toBe("⌃⌥F5");
        expect(hotkeyText("ctrl+alt+cmd+.")).toBe("⌃⌥⌘.");
    });

    it("reads it as the Timer does: any case, spaces, long names, and ctrl++ for the plus key's place", () => {
        expect(hotkeyText(" Control + Option + Command + T ")).toBe("⌃⌥⌘T");
        expect(hotkeyText("ctrl++")).toBe("⌃=");
    });

    it("names the default for a key the Timer can't read, as the Timer then uses it", () => {
        for (const odd of ["", "shift+a", "t", "hyper+t", "ctrl+alt+nope", "ctrl+alt+"]) expect(hotkeyText(odd)).toBe("⌃⌥⌘T");
    });
});
