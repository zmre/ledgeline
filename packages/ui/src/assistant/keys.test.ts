// The assistant's shortcuts (plan 49 A8) through the real dispatcher: with the
// assistant off they neither fire, nor arm `g`, nor show on the `?` sheet (A1).

import {describe, expect, it, vi} from "vitest";
import {fieldBindings, handleKey, helpSections, resolveBindings} from "#ui/keys/dispatch.js";
import {assistantBindings, type AssistantKeyDeps} from "./keys";

function deps(enabled: boolean, onFullView = false): AssistantKeyDeps & {calls: string[]} {
    const calls: string[] = [];
    return {
        calls,
        enabled: () => enabled,
        onFullView: () => onFullView,
        togglePanel: () => calls.push("toggle"),
        focusInput: () => calls.push("focus"),
        openFullView: () => calls.push("full"),
    };
}

const key = (k: string, mods: {metaKey?: boolean; ctrlKey?: boolean} = {}) => ({
    key: k,
    ctrlKey: false,
    altKey: false,
    metaKey: false,
    shiftKey: false,
    ...mods,
});
const layer = (d: AssistantKeyDeps) => resolveBindings([{id: "global", bindings: assistantBindings(d), seq: 1}]);
/** The platform's `mod` (Cmd on a Mac, Ctrl elsewhere): either spelling, whichever this runner resolves. */
const modJ = [key("j", {metaKey: true}), key("j", {ctrlKey: true})];

function runModJ(active: ReturnType<typeof layer>): boolean {
    return modJ.some((event) => {
        const decision = handleKey(active, "", event);
        if (decision.kind === "run") decision.binding.run();
        return decision.kind === "run";
    });
}

describe("UNIT assistant keys", () => {
    it("toggles the panel with mod+j and opens the full view with g a when on", () => {
        const d = deps(true);
        const active = layer(d);
        expect(runModJ(active)).toBe(true);
        expect(handleKey(active, "", key("g"))).toEqual({kind: "pending", sequence: "g"});
        const decision = handleKey(active, "g", key("a"));
        expect(decision.kind).toBe("run");
        if (decision.kind === "run") decision.binding.run();
        expect(d.calls).toEqual(["toggle", "full"]);
    });

    it("focuses the input instead of opening a panel on the full view", () => {
        const d = deps(true, true);
        runModJ(layer(d));
        expect(d.calls).toEqual(["focus"]);
    });

    it("works from the chat's own input (a field)", () => {
        expect(fieldBindings(layer(deps(true))).map((b) => b.label)).toEqual(["Show or hide the assistant"]);
    });

    it("is absent when off: no key fires, g doesn't arm, nothing on the help sheet", () => {
        const d = deps(false);
        const active = layer(d);
        expect(active).toEqual([]);
        expect(runModJ(active)).toBe(false);
        expect(handleKey(active, "", key("g"))).toEqual({kind: "ignore"});
        expect(helpSections(active)).toEqual([]);
        expect(d.calls).toEqual([]);
    });

    it("lists both on the help sheet when on", () => {
        const sections = helpSections(layer(deps(true)));
        expect(sections.flatMap((s) => s.rows.map((r) => `${s.group}: ${r.label}`))).toEqual([
            "Global: Show or hide the assistant",
            "Navigation: Go to Assistant",
        ]);
    });

    it("reads enabled at dispatch, so turning it on needs no re-registration", () => {
        let on = false;
        const d = {...deps(false), enabled: () => on};
        const spy = vi.spyOn(d, "togglePanel");
        const bindings = assistantBindings(d);
        expect(resolveBindings([{id: "g", bindings, seq: 1}])).toHaveLength(0);
        on = true;
        expect(runModJ(resolveBindings([{id: "g", bindings, seq: 1}]))).toBe(true);
        expect(spy).toHaveBeenCalledOnce();
    });
});
