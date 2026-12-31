// The Custom tab against a fake engine: every state it can be in has its own
// words and its own way on, and choosing goes by the ids the engine handed out.

import {fireEvent, render, screen, waitFor, within} from "@testing-library/svelte";
import {afterEach, describe, expect, it, vi} from "vitest";
import {customReport} from "#lib/stores/customReport.svelte.js";
import {reportFilter} from "#lib/stores/reportFilter.svelte.js";
import {connectFakeEngine, FAKE_ENGINE} from "#lib/testing/fakeEngine.js";
import CustomReportPanel from "./CustomReportPanel.svelte";

const block = (title: string, over: Record<string, unknown> = {}): Record<string, unknown> => ({
    title,
    svg: `<svg class="lr" tabindex="0"><title>${title}</title><g class="mark" tabindex="-1" data-label="Jan: $1"></g><g class="mark" tabindex="-1" data-label="Feb: $2"></g></svg>`,
    html: null,
    htmlFirst: false,
    alt: "",
    hasTable: true,
    inExcel: false,
    warnings: [],
    notes: [],
    problem: null,
    ...over,
});

const shown = (over: Record<string, unknown> = {}): Record<string, unknown> => ({
    report: "Spending",
    file: "reports/spending.md",
    title: "By month",
    journals: null,
    notice: null,
    includeChart: false,
    problem: null,
    block: block("By month"),
    ...over,
});

const REPORTS = [
    {id: "id-club", title: "Club", file: "reports/club.md"},
    {id: "id-spending", title: "Spending", file: "reports/spending.md"},
];

interface Sent {
    path: string;
    body: unknown;
}

interface Engine {
    sent: Sent[];
    status: Record<string, unknown>;
    /** Answers that aren't 200, by the route's last word. */
    failing: Record<string, Response>;
    kept: string | null;
}

async function engine(status: Record<string, unknown>): Promise<Engine> {
    await connectFakeEngine();
    const state: Engine = {sent: [], status, failing: {}, kept: null};
    vi.stubGlobal("fetch", (input: RequestInfo | URL, init?: RequestInit) => {
        const {pathname} = new URL(String(input));
        const body: unknown = typeof init?.body === "string" ? JSON.parse(init.body) : null;
        state.sent.push({path: pathname, body});
        const last = pathname.split("/").pop() ?? "";
        const answers: Record<string, unknown> = {
            "custom-report": state.status,
            reports: {reports: REPORTS, truncated: false},
            browse: {report: {id: "id-else", title: "Elsewhere", file: "~/notes/else.md"}},
            blocks: {
                title: "Spending",
                blocks: [
                    {index: 0, title: "By payee"},
                    {index: 1, title: "By month"},
                ],
            },
            preview: block((body as {index?: number} | null)?.index === 0 ? "By payee" : "By month"),
            choose: {kept: state.kept},
            open: {done: true},
        };
        const failed = state.failing[last];
        if (failed !== undefined) return Promise.resolve(failed.clone());
        return Promise.resolve(last in answers ? Response.json(answers[last]) : new Response("no route", {status: 404}));
    });
    return state;
}

const refused = (status: number, message: string): Response => Response.json({error: message}, {status});

const desktop = {canBrowse: true, canOpen: true};
const server = {canBrowse: false, canOpen: false};

/** Mount on this engine's answer: the store is the app's one, so it still holds the last test's. */
async function mount(): Promise<void> {
    await customReport.load(FAKE_ENGINE, {width: 900});
    render(CustomReportPanel, {serverUrl: FAKE_ENGINE});
    await waitFor(() => expect(customReport.refreshing).toBe(false));
}

afterEach(() => {
    vi.unstubAllGlobals();
    vi.restoreAllMocks();
});

describe("COMPONENT CustomReportPanel", () => {
    it("says what the tab is for until something is chosen", async () => {
        await engine({...server, shown: null});
        await mount();
        const empty = screen.getByTestId("custom-empty");
        expect(empty.textContent).toContain("Show one of your own reports here. Reports are made in Ledgeline Reporter.");
        expect(within(empty).getByTestId("custom-get-reporter").getAttribute("href")).toBe("https://zmre.github.io/ledgeline/reporter/");
    });

    it("shows the block, where it is from, and opens Reporter from the desktop", async () => {
        const state = await engine({...desktop, shown: shown()});
        await mount();
        expect(screen.getByTestId("report-block").querySelector("svg")).not.toBeNull();
        expect(screen.getByTestId("custom-from").textContent?.replace(/\s+/g, " ").trim()).toBe(
            "From Spending · made in Ledgeline Reporter · Open in Reporter"
        );
        // The chart carries its title, so the heading is for screen readers only.
        expect(screen.getByTestId("custom-title").className).toBe("sr-only");
        await fireEvent.click(screen.getByTestId("custom-open"));
        expect(state.sent.at(-1)).toEqual({path: "/api/custom-report/open", body: {}});
        expect(screen.queryByTestId("custom-get-reporter")).toBeNull();
    });

    it("offers the download once opening shows Reporter isn't there", async () => {
        const state = await engine({...desktop, shown: shown()});
        state.failing.open = refused(500, "Ledgeline Reporter isn't installed on this Mac");
        await mount();
        await fireEvent.click(screen.getByTestId("custom-open"));
        const said = await screen.findByTestId("custom-open-failed");
        expect(said.textContent).toContain("Ledgeline Reporter isn't installed on this Mac");
        expect(within(said).getByTestId("custom-get-reporter")).toBeTruthy();
    });

    it("has only the link without a desktop, and names the journals of other books", async () => {
        await engine({...server, shown: shown({journals: ["club/club.journal"]})});
        await mount();
        expect(screen.queryByTestId("custom-open")).toBeNull();
        expect(screen.getByTestId("custom-from").textContent?.replace(/\s+/g, " ")).toContain("From Spending, which reads club/club.journal · made in");
        expect(screen.getByTestId("custom-get-reporter")).toBeTruthy();
    });

    it.each([
        ["missing", "reports/spending.md isn't there any more.", true],
        ["changed", "That chart has changed. Choose it again.", true],
        ["noJournal", "This report has no journal yet.", false],
        ["needsReporter", "Only hledger can work this one out.", false],
        ["failed", "Unknown account", false],
    ])("gives a %s report its own message", async (kind, message, again) => {
        await engine({...server, shown: shown({problem: {kind, message}, block: null})});
        await mount();
        const problem = screen.getByTestId("custom-problem");
        expect(problem.dataset.kind).toBe(kind);
        expect(problem.textContent).toContain(message);
        expect(within(problem).queryByRole("button", {name: "Choose again…"}) !== null).toBe(again);
        expect(screen.queryByTestId("report-block")).toBeNull();
        expect(screen.getByTestId("custom-title").className).not.toContain("sr-only");
        expect(screen.getByTestId("custom-change")).toBeTruthy();
    });

    it("says a filter leaves it alone, and only while there is one", async () => {
        await engine({...server, shown: shown({block: block("By month", {warnings: ["line 4: no such option"]}), notice: "Reads a file outside its folder."})});
        await mount();
        expect(screen.queryByTestId("custom-unfiltered")).toBeNull();
        expect(screen.getAllByTestId("custom-note").map((note) => note.textContent)).toEqual(["line 4: no such option", "Reads a file outside its folder."]);
        vi.spyOn(reportFilter, "applied", "get").mockReturnValue("payee:rye");
        document.body.replaceChildren();
        await mount();
        expect(screen.getByTestId("custom-unfiltered").textContent).toContain("not just payee:rye");
    });

    it("reads the marks with the arrow keys, naming each", async () => {
        await engine({...server, shown: shown()});
        await mount();
        const svg = screen.getByTestId("report-block").querySelector("svg") as SVGSVGElement;
        svg.focus();
        await fireEvent.keyDown(svg, {key: "ArrowRight"});
        expect((await screen.findByTestId("report-block-tip")).textContent?.trim()).toBe("Jan: $1");
        await fireEvent.keyDown(document.activeElement as Element, {key: "End"});
        await waitFor(() => expect(screen.getByTestId("report-block-tip").textContent?.trim()).toBe("Feb: $2"));
    });
});

describe("COMPONENT ReportChooser", () => {
    it("chooses a report, then a block with its preview, by the engine's ids", async () => {
        const state = await engine({...server, shown: null});
        await mount();
        await fireEvent.click(screen.getByTestId("custom-choose-report"));
        await fireEvent.click(await screen.findByText("reports/spending.md"));
        const payee = await screen.findByRole("radio", {name: "By payee"});
        await waitFor(() => expect((payee as HTMLInputElement).checked).toBe(true));
        await waitFor(() => expect(within(screen.getByTestId("custom-preview")).getByTestId("report-block")).toBeTruthy());
        expect(state.sent.find((s) => s.path.endsWith("/preview"))?.body).toEqual({report: "id-spending", index: 0, width: 900});

        state.kept = "ui-prefs.toml is a link";
        state.status = {...server, shown: shown()};
        await fireEvent.click(screen.getByRole("radio", {name: "By month"}));
        await fireEvent.click(screen.getByTestId("custom-choose"));
        await waitFor(() => expect(screen.queryByTestId("custom-chooser")).toBeNull());
        expect(state.sent.find((s) => s.path.endsWith("/choose"))?.body).toEqual({report: "id-spending", index: 1});
        expect((await screen.findByTestId("custom-title")).textContent?.trim()).toBe("By month");
        expect(screen.getByTestId("custom-not-kept").textContent).toContain("ui-prefs.toml is a link");
        // No request carries a file: only ids, places and widths.
        expect(JSON.stringify(state.sent.map((s) => s.body))).not.toContain(".md");
    });

    it("opens on the block on screen, and goes back to the other reports", async () => {
        await engine({...server, shown: shown()});
        await mount();
        await fireEvent.click(screen.getByTestId("custom-change"));
        await waitFor(() => expect((screen.getByRole("radio", {name: "By month"}) as HTMLInputElement).checked).toBe(true));
        await fireEvent.click(screen.getByTestId("custom-back"));
        expect(await screen.findByText("reports/club.md")).toBeTruthy();
        expect(screen.queryByTestId("custom-browse")).toBeNull();
        await fireEvent.keyDown(document.activeElement ?? document.body, {key: "Escape"});
        await waitFor(() => expect(screen.queryByTestId("custom-chooser")).toBeNull());
    });

    it("browses for one kept elsewhere, and says why a file won't do", async () => {
        const state = await engine({...desktop, shown: null});
        await mount();
        await fireEvent.click(screen.getByTestId("custom-choose-report"));
        await screen.findByText("reports/club.md");
        state.failing.browse = refused(400, "~/notes/list.md isn't a report.");
        await fireEvent.click(screen.getByTestId("custom-browse"));
        expect((await screen.findByTestId("custom-choose-failed")).textContent).toContain("isn't a report");
        delete state.failing.browse;
        await fireEvent.click(screen.getByTestId("custom-browse"));
        expect(await screen.findByText("~/notes/else.md")).toBeTruthy();
        expect(screen.queryByTestId("custom-choose-failed")).toBeNull();
        expect(state.sent.filter((s) => s.path.endsWith("/browse")).map((s) => s.body)).toEqual([{}, {}]);
    });
});
