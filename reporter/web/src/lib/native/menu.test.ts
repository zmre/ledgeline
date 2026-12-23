import {describe, expect, it} from "vitest";
import {isActionId} from "#lib/keys/actions.js";
import {frameInsets} from "./insets.js";
import {REPORTER_SECTION_IDS, menuEntries, nativeSections, nativeTitle, type MenuInput} from "./menu.js";

const on = (over: Partial<MenuInput> = {}): MenuInput => ({place: "reports", view: "dashboard", problems: 0, assistant: false, wide: false, ...over});
const ids = (input: MenuInput): string[] => menuEntries(input).map((e) => e.id);

describe("UNIT the native menu", () => {
    it("lists the sections the Swift side knows, the current one active", () => {
        const sections = nativeSections("metrics");
        expect(sections.map((s) => s.id)).toEqual([...REPORTER_SECTION_IDS]);
        expect(sections.filter((s) => s.active).map((s) => s.id)).toEqual(["metrics"]);
    });

    it("is titled by what is open, else by the section", () => {
        expect(nativeTitle("reports", "Fitness", null)).toBe("Fitness");
        expect(nativeTitle("reports", null, null)).toBe("Reports");
        expect(nativeTitle("metrics", "Fitness", "weight")).toBe("weight");
        expect(nativeTitle("settings", "Fitness", "weight")).toBe("Settings");
    });

    it("runs only registered actions", () => {
        expect(ids(on({problems: 2, assistant: true, wide: true})).every(isActionId)).toBe(true);
    });

    it("offers the views the report isn't shown in", () => {
        expect(ids(on()).filter((id) => id.startsWith("view-"))).toEqual(["view-document", "view-slides"]);
    });

    it("offers only finding and making reports with none open", () => {
        expect(ids(on({view: null}))).toEqual(["quick-log", "browse", "new-report"]);
    });

    it("leaves a dashboard's layout to a screen with room for it", () => {
        expect(ids(on())).not.toContain("report.layout");
        expect(ids(on({wide: true}))).toContain("report.layout");
    });

    it("counts problems, and says nothing of none", () => {
        expect(ids(on())).not.toContain("problems");
        expect(menuEntries(on({place: "metrics", view: null, problems: 1})).map((e) => e.label)).toEqual(["Log…", "1 problem"]);
        expect(menuEntries(on({place: "settings", view: null, problems: 3})).map((e) => e.label)).toEqual(["Log…", "3 problems"]);
    });
});

describe("UNIT the report's insets", () => {
    const screen = {top: 59, right: 1, bottom: 34, left: 2};
    it("are the whole screen's when the report fills it", () => expect(frameInsets(screen, true)).toEqual(screen));
    it("are the home indicator's alone under the native bar", () => expect(frameInsets(screen, false)).toEqual({top: 0, right: 0, bottom: 34, left: 0}));
});
