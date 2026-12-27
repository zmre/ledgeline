// The New report dialog: the file name it says is the one it asks for, and
// a dashboard's editor opens on the report that was created.
import {fireEvent, render, screen} from "@testing-library/svelte";
import {tick} from "svelte";
import {beforeEach, describe, expect, it, vi} from "vitest";
import {editor} from "#lib/editor/editor.svelte.js";
import NewReportDialog from "./NewReportDialog.svelte";

vi.mock("#lib/editor/api.js", () => ({
    fetchNewOptions: vi.fn(() =>
        Promise.resolve({
            presets: [{id: "blank", label: "Blank", dashboard: false}],
            gallery: [{id: "worth", title: "Net worth", description: "", group: "Money"}],
            starters: [],
        })
    ),
    fetchJournals: vi.fn(() => Promise.resolve({journals: [], main: []})),
    fetchFolders: vi.fn(() => Promise.resolve([""])),
}));
vi.mock("#lib/app.svelte.js", () => ({app: {path: null, current: null}}));

const create = vi.spyOn(editor, "create").mockResolvedValue();
beforeEach(() => create.mockClear());

async function open(): Promise<void> {
    render(NewReportDialog);
    await vi.waitFor(() => screen.getByTestId("new-gallery-worth"));
}
const said = (): string => screen.getByTestId("new-creates").textContent.replace(/\s+/g, " ").trim();

describe("new report dialog", () => {
    it("asks for the typed title's file name with a gallery report", async () => {
        await open();
        await fireEvent.input(screen.getByTestId("new-title"), {target: {value: "My health"}});
        await tick();
        screen.getByTestId("new-gallery-worth").focus();
        await tick();
        expect(said()).toContain("my-health.md");
        await fireEvent.click(screen.getByTestId("new-gallery-worth"));
        expect(create.mock.calls[0]?.[0]).toMatchObject({kind: "gallery", name: "my-health.md"});
    });

    it("doesn't name a file for an untitled gallery report, which names its own", async () => {
        await open();
        expect(said()).toContain("new-report.md");
        screen.getByTestId("new-gallery-worth").focus();
        await tick();
        expect(said()).not.toContain("new-report.md");
        await fireEvent.click(screen.getByTestId("new-gallery-worth"));
        expect(create.mock.calls[0]?.[0].name).toBeUndefined();
    });
});
