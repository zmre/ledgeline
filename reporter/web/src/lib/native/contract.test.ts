// The JS ↔ Swift contract for Reporter's app, checked from the JS side.
//
// The iOS apps name every piece of the bridge in Swift STRING LITERALS, so a
// rename on either side compiles and silently breaks the app: this reads the
// Swift sources and asserts the literals Reporter's SPA uses are all there.
// The section ids are looked for only in Reporter's own file; the rest is
// shared. Skipped (not failed) on a checkout with no apple/ios sources.

import {readdirSync, readFileSync, statSync} from "node:fs";
import {join} from "node:path";
import {fileURLToPath} from "node:url";
import {describe, expect, it} from "vitest";
import {ZOOM_EVENT} from "#ui/theme/zoom.svelte.js";
import {MESSAGE_HANDLER, NATIVE_API, NATIVE_CLASS, NATIVE_GLOBAL} from "#ui/native/detect.js";
import {FULL_ENTRY_EVENT} from "./app.js";
import {REPORTER_SECTION_IDS} from "./menu.js";

const IOS_ROOT = fileURLToPath(new URL("../../../../../apple/ios", import.meta.url));
const SECTIONS_FILE = join(IOS_ROOT, "Reporter", "ReporterSections.swift");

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

describe.skipIf(files.length === 0)("the Swift side of Reporter's bridge", () => {
    it("lists every section id Reporter's SPA can publish, as a literal, in its own file", () => {
        expect(sectionsSwift, SECTIONS_FILE).toContain("enum ReporterSectionID: String, CaseIterable");
        for (const id of REPORTER_SECTION_IDS) {
            expect(sectionsSwift, `"${id}"`).toContain(`= "${id}"`);
        }
    });

    it("lists no section the SPA does not publish", () => {
        const body = /enum ReporterSectionID[^{]*\{([\s\S]*?)\n\s*var symbol/.exec(sectionsSwift)?.[1] ?? "";
        const ids = [...body.matchAll(/case \w+ = "([^"]+)"/g)].map((m) => m[1]);
        expect(ids).toEqual([...REPORTER_SECTION_IDS]);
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

    it("knows every message Reporter's page sends, and its fields", () => {
        for (const literal of ["page", "chrome", "hidden", "immersive"]) {
            expect(swift, `"${literal}"`).toContain(`"${literal}"`);
        }
    });

    it("answers Reporter's own messages and sends its event", () => {
        for (const literal of ["app", "log", "slot", "report", "health", FULL_ENTRY_EVENT]) expect(swift, literal).toContain(`"${literal}"`);
    });

    it("dispatches the page's zoom event for a pinch", () => {
        expect(swift).toContain(`"${ZOOM_EVENT}"`);
    });

    it("sets the screen-edge properties Reporter's app.css reads", () => {
        const css = readFileSync(fileURLToPath(new URL("../../app.css", import.meta.url)), "utf8");
        for (const side of ["top", "right", "bottom", "left"]) {
            expect(swift).toContain(`"--ll-native-${side}"`);
            expect(css).toContain(`var(--ll-native-${side}`);
        }
        expect(css).toContain(`html.${NATIVE_CLASS}`);
    });
});
