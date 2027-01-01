// The pages have one order, and five places say it: the header's tabs, the `?`
// sheet's sections and its list of keys, and the iOS app's menu on both sides
// of its bridge. Read from the sources, because none of them can import the
// others.

import {readFileSync} from "node:fs";
import {fileURLToPath} from "node:url";
import {describe, expect, it} from "vitest";
import {LEDGELINE_KEY_GROUPS} from "#lib/keys/groups.js";
import {SECTION_IDS} from "#ui/native/bridge.svelte.js";

const ORDER = ["journal", "reports", "holdings", "imports", "budget", "projections", "invoices"];

const source = (path: string): string => readFileSync(fileURLToPath(new URL(path, import.meta.url)), "utf8");
const all = (text: string, pattern: RegExp): string[] => [...text.matchAll(pattern)].map((found) => found[1].toLowerCase());
/** `names`, those of them that are pages. */
const pages = (names: readonly string[]): string[] => names.map((name) => name.toLowerCase()).filter((name) => ORDER.includes(name));
const without = (...left: string[]): string[] => ORDER.filter((page) => !left.includes(page));

describe("the order of the pages", () => {
    it("is the header's", () => {
        expect(all(source("./+layout.svelte"), /\{id: "(\w+)", href/g)).toEqual(ORDER);
    });

    it("is the `?` sheet's, for its sections and for the keys that go to them", () => {
        expect(pages(LEDGELINE_KEY_GROUPS)).toEqual(without("invoices"));
        expect(pages(all(source("../lib/keys/navBindings.ts"), /label: "Go to (\w+)"/g))).toEqual(without("invoices"));
    });

    it("is the iOS app's menu's, which has no Imports", () => {
        expect(pages(SECTION_IDS)).toEqual(without("imports", "invoices"));
        const swift = source("../../../apple/ios/Ledgeline/LedgelineSections.swift");
        expect(all(swift, /case \w+ = "(\w+)"/g)).toEqual([...SECTION_IDS]);
    });
});
