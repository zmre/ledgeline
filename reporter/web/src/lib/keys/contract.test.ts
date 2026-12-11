// The keymap contract: every action has a keyboard path.
//
// - every action has a key or a palette entry;
// - no key is bound twice in one scope, and since the global and report
//   scopes are active together, no key appears in both either;
// - no built action takes a key a later phase has reserved;
// - every button the SPA draws is an `ActionButton` for a registered action,
//   or a dialog's own control marked `data-control` (Close, a list row);
// - every `ActionButton action="…"` names a registered action.
import {readdirSync, readFileSync, statSync} from "node:fs";
import {join} from "node:path";
import {describe, expect, it} from "vitest";
import {canonical} from "#ui/keys/chord.js";
import {ACTIONS, ACTIVE_TOGETHER, PLANNED_ACTIONS, isActionId, paletteRows, scopeLayer, type ActionDef, type ActionId} from "./actions";

const SRC = join(import.meta.dirname, "..", "..");

function svelteFiles(dir: string): string[] {
    return readdirSync(dir).flatMap((name) => {
        const path = join(dir, name);
        if (statSync(path).isDirectory()) return svelteFiles(path);
        return name.endsWith(".svelte") ? [path] : [];
    });
}

const defs = ACTIONS as readonly ActionDef[];

describe("keymap contract", () => {
    it("gives every action a key or a palette entry", () => {
        for (const def of defs) expect(def.keys.length > 0 || def.palette !== false, def.id).toBe(true);
    });

    it("has unique ids", () => {
        expect(new Set(defs.map((d) => d.id)).size).toBe(defs.length);
    });

    it("binds no key twice among scopes live together, on either platform", () => {
        for (const [mac, scopes] of [true, false].flatMap((mac) => ACTIVE_TOGETHER.map((scopes) => [mac, scopes] as const))) {
            const seen = new Map<string, string>();
            for (const def of defs.filter((d) => scopes.includes(d.scope))) {
                for (const keys of def.keys) {
                    const key = canonical(keys, mac);
                    expect(seen.get(key), `${def.id} and ${seen.get(key)} both bind ${key}`).toBeUndefined();
                    seen.set(key, def.id);
                }
            }
        }
    });

    it("leaves later phases' keys free", () => {
        const reserved = new Set(PLANNED_ACTIONS.flatMap((p) => p.keys.map((k) => canonical(k, true))));
        for (const def of defs) for (const keys of def.keys) expect(reserved.has(canonical(keys, true)), `${def.id}: ${keys}`).toBe(false);
        for (const planned of PLANNED_ACTIONS) expect(isActionId(planned.id), planned.id).toBe(false);
    });

    it("builds one binding per key, listing only the first", () => {
        const handlers = new Map<ActionId, {run: () => void}>(defs.map((d) => [d.id as ActionId, {run: () => {}}]));
        const lookup = (id: ActionId) => handlers.get(id);
        const bindings = (["global", "report", "track"] as const).flatMap((scope) => scopeLayer(scope, lookup).bindings);
        expect(bindings.length).toBe(defs.reduce((n, d) => n + d.keys.length, 0));
        expect(bindings.filter((b) => b.help !== false).length).toBe(defs.filter((d) => d.keys.length > 0).length);
        // Every palette action shows when its handler is mounted.
        expect(paletteRows(lookup).length).toBe(defs.filter((d) => d.palette !== false).length);
        expect(paletteRows(() => undefined)).toEqual([]);
    });

    it("gives a writing action's keys no auto-repeat", () => {
        const lookup = () => ({run: () => {}});
        const track = scopeLayer("track", lookup).bindings;
        const writes = new Set(defs.filter((d) => d.writes === true).flatMap((d) => d.keys));
        expect(writes.has(" ")).toBe(true);
        for (const binding of track) expect(binding.once === true, binding.keys).toBe(writes.has(binding.keys));
    });

    it("draws every button from the registry", () => {
        const files = svelteFiles(join(SRC, "lib")).concat(svelteFiles(join(SRC, "routes")));
        expect(files.length).toBeGreaterThan(0);
        for (const file of files) {
            const text = readFileSync(file, "utf8");
            for (const match of text.matchAll(/<button\b[^>]*>/g)) {
                const tag = match[0];
                const ok = file.endsWith("ActionButton.svelte") ? tag.includes("data-action") : tag.includes("data-control");
                expect(ok, `${file}: ${tag}`).toBe(true);
            }
            for (const match of text.matchAll(/<ActionButton\b[^>]*\baction="([^"]+)"/g)) {
                expect(isActionId(match[1]), `${file}: ${match[1]}`).toBe(true);
            }
        }
    });
});

describe("menu actions", () => {
    it("are registered actions, and only those run", async () => {
        const {MENU_ACTIONS, menuAction} = await import("./actions");
        for (const id of MENU_ACTIONS) expect(isActionId(id), id).toBe(true);
        expect(menuAction("settings")).toBe("settings");
        expect(menuAction("next-block")).toBeNull();
        expect(menuAction(42)).toBeNull();
    });

    it("match the desktop menu's accelerators", () => {
        const keysOf = (id: string) => defs.find((d) => d.id === id)?.keys.map((k) => canonical(k, true)) ?? [];
        expect(keysOf("settings")).toContain(canonical("mod+,", true));
        expect(keysOf("export-menu")).toContain(canonical("mod+e", true));
    });
});
