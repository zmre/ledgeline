// The JS ↔ Swift contract for the invoicer's app (plans/51-invoicer-ios.md,
// over plans/42-mobile-app.md), checked from the JS side: the invoicer twin
// of web/src/lib/native/contract.test.ts.
//
// The iOS apps name every piece of the bridge in Swift STRING LITERALS: the
// message handler, the `window.ledgelineNative` calls, the injected global
// and class, the message types, and each app's section ids. A rename on
// either side compiles and silently breaks the app, so this reads the Swift
// sources and asserts the literals the invoicer's SPA uses are all there.
// The bridge itself is shared Swift (Ledgeline's today, apple/ios/Shared/
// after plan 51's phase 2), so its literals are looked for in every Swift
// file; the section ids only in the invoicer's own. Skipped (not failed) on
// a checkout with no apple/ios sources.

import {readdirSync, readFileSync, statSync} from "node:fs";
import {join} from "node:path";
import {fileURLToPath} from "node:url";
import {describe, expect, it} from "vitest";
import {ZOOM_EVENT} from "#ui/theme/zoom.svelte.js";
import {MESSAGE_HANDLER, NATIVE_API, NATIVE_CLASS, NATIVE_GLOBAL} from "#ui/native/detect.js";
import {INVOICER_SECTION_IDS} from "./menu.js";

const IOS_ROOT = fileURLToPath(new URL("../../../../../apple/ios", import.meta.url));
const SECTIONS_FILE = join(IOS_ROOT, "Invoicer", "InvoicerSections.swift");

function swiftFiles(dir: string): string[] {
    let entries: string[];
    try {
        entries = readdirSync(dir);
    } catch {
        return [];
    }
    return entries.flatMap((name) => {
        const path = join(dir, name);
        if (statSync(path).isDirectory()) return swiftFiles(path);
        return name.endsWith(".swift") ? [path] : [];
    });
}

const files = swiftFiles(IOS_ROOT);
const swift = files.map((path) => readFileSync(path, "utf8")).join("\n");
const sectionsSwift = files.includes(SECTIONS_FILE) ? readFileSync(SECTIONS_FILE, "utf8") : "";

describe.skipIf(files.length === 0)("the Swift side of the invoicer's bridge", () => {
    it("lists every section id the invoicer's SPA can publish, as a literal, in its own file", () => {
        expect(sectionsSwift, SECTIONS_FILE).toContain("enum InvoicerSectionID: String, CaseIterable");
        for (const id of INVOICER_SECTION_IDS) {
            expect(sectionsSwift, `"${id}"`).toContain(`= "${id}"`);
        }
    });

    it("lists no section the SPA does not publish", () => {
        const body = /enum InvoicerSectionID[^{]*\{([\s\S]*?)\n\s*var symbol/.exec(sectionsSwift)?.[1] ?? "";
        const ids = [...body.matchAll(/case \w+ = "([^"]+)"/g)].map((m) => m[1]);
        expect(ids).toEqual([...INVOICER_SECTION_IDS]);
    });

    it("registers the message handler the page posts to", () => {
        expect(swift).toContain(`"${MESSAGE_HANDLER}"`);
    });

    it("calls every window.ledgelineNative method the page installs", () => {
        for (const method of ["navigate", "action", "back", "state", "refresh"]) {
            expect(swift, `${NATIVE_API}.${method}`).toContain(`${NATIVE_API}.${method}`);
        }
    });

    it("injects the global and the class native mode keys off", () => {
        expect(swift).toContain(NATIVE_GLOBAL);
        expect(swift).toContain(NATIVE_CLASS);
    });

    it("knows every message type and haptic style the page sends", () => {
        for (const literal of ["page", "share", "haptic", "light", "success", "warning"]) {
            expect(swift, `"${literal}"`).toContain(`"${literal}"`);
        }
    });

    it("dispatches the page's zoom event for a pinch", () => {
        expect(swift).toContain(`"${ZOOM_EVENT}"`);
    });

    it("sets the bottom-inset property the invoicer's app.css reads", () => {
        const css = readFileSync(fileURLToPath(new URL("../../app.css", import.meta.url)), "utf8");
        expect(swift).toContain('"--ll-native-bottom"');
        expect(css).toContain("var(--ll-native-bottom");
        expect(css).toContain(`html.${NATIVE_CLASS}`);
    });
});
