// The proposal card, mounted over a fake engine. What is
// pinned here is what may write the books: Approve exists only for a pending,
// approvable proposal; a subset is sent as exactly those indices; a restage
// is shown, not written; an undo refusal is shown verbatim.

import {fireEvent, render, screen, within} from "@testing-library/svelte";
import {describe, expect, it, vi} from "vitest";
import {ConflictError} from "#ui/api/client.js";
import type {AssistantApi} from "../api";
import {AssistantChat} from "../chatStore.svelte";
import {localProfile} from "../fixtures";
import {pendingApi} from "../testApi";
import type {ProposalItem} from "../transcript";
import type {WireProposal} from "../types";
import ChangesHistory from "./ChangesHistory.svelte";
import {proposalBody, proposalItem} from "./fixtures";
import ProposalCard from "./ProposalCard.svelte";

function mount(body: WireProposal, item: ProposalItem = proposalItem(), overrides: Partial<AssistantApi> = {}) {
    const api: AssistantApi = {
        ...pendingApi(),
        proposal: vi.fn(async () => body),
        ...overrides,
    };
    const booksChanged = vi.fn();
    const chat = new AssistantChat(() => api, undefined, booksChanged);
    chat.items = [item];
    render(ProposalCard, {item, chat});
    return {api, chat, booksChanged};
}

const card = () => screen.getByTestId("proposal-card");

describe("COMPONENT ProposalCard", () => {
    it("labels an ordinary change as before, with no kind attribute", async () => {
        mount(proposalBody());
        await screen.findByTestId("proposal-approve");
        expect(card().textContent).toContain("Proposed change");
        expect(card().hasAttribute("data-kind")).toBe(false);
    });

    it("labels a host file proposal by its kind", async () => {
        mount(proposalBody({kind: "entries", report: null}));
        await screen.findByTestId("proposal-approve");
        expect(card().getAttribute("data-kind")).toBe("entries");
        expect(card().textContent).toContain("Proposed tracker entries");
    });

    it("shows every new file of an import-files proposal open, in full", async () => {
        const files = ["imports/payouts.largs", "imports/payouts.rules"].map((id) => ({
            id,
            diff: `--- ${id}\n+++ ${id}\n@@ -0,0 +1,2 @@\n+first line of ${id}\n+second line\n`,
        }));
        mount(proposalBody({kind: "files", report: null, files}));
        await screen.findByTestId("proposal-approve");
        expect(card().getAttribute("data-kind")).toBe("files");
        expect(card().textContent).toContain("Proposed new files");
        const diffs = screen.getAllByTestId("proposal-diff");
        expect(diffs.map((d) => d.hasAttribute("open"))).toEqual([true, true]);
        expect(diffs[1].textContent).toContain("+first line of imports/payouts.rules");
        expect(screen.queryByTestId("proposal-open-report")).toBeNull();
    });

    it("offers Open report on an applied block only when the host opens reports", async () => {
        const applied = proposalBody({kind: "block", report: "reports/health.md", state: {state: "applied", changeset: "c1"}, approvable: false});
        const item = proposalItem({state: {state: "applied", changeset: "c1"}, approvable: false});
        const {chat} = mount(applied, item);
        await screen.findByTestId("proposal-applied");
        expect(card().textContent).toContain("Proposed report block");
        expect(screen.queryByTestId("proposal-open-report")).toBeNull();
        const open = vi.fn();
        chat.onOpenReport = open;
        await fireEvent.click(await screen.findByTestId("proposal-open-report"));
        expect(open).toHaveBeenCalledWith("reports/health.md");
    });

    it("shows the title, rationale, edits, grouped checks and the diff", async () => {
        mount(proposalBody());
        await screen.findByTestId("proposal-approve");
        expect(card().textContent).toContain("The receipt lists iCloud and an app.");
        const checks = screen.getAllByTestId("proposal-check");
        expect(checks.map((c) => c.getAttribute("data-ok"))).toEqual(["true", "null", "true"]);
        expect(card().textContent).toContain("Promised by the assistant");
        expect(within(checks[1]).getByText("not run")).toBeTruthy();
        const diff = screen.getByTestId("proposal-diff");
        expect(diff.querySelector("summary")?.textContent).toContain("main.journal");
        expect([...diff.querySelectorAll("[data-kind]")].map((n) => n.getAttribute("data-kind"))).toEqual([
            "meta",
            "meta",
            "hunk",
            "context",
            "del",
            "add",
            "add",
            "context",
        ]);
    });

    it("approves the staged edits as they are with an empty body, and re-reads the books", async () => {
        const approve = vi.fn(async () => ({
            applied: true as const,
            changeset: "c1",
            proposal: proposalBody({state: {state: "applied", changeset: "c1"}, approvable: false}),
        }));
        const {booksChanged} = mount(proposalBody(), proposalItem(), {approve});
        await fireEvent.click(await screen.findByTestId("proposal-approve"));
        await vi.waitFor(() => expect(approve).toHaveBeenCalledWith("s1", "p1", undefined));
        await vi.waitFor(() => expect(screen.getByTestId("proposal-applied")).toBeTruthy());
        expect(booksChanged).toHaveBeenCalledOnce();
        expect(screen.queryByTestId("proposal-approve")).toBeNull();
        expect(screen.getByTestId("proposal-undo")).toBeTruthy();
    });

    it("sends a chosen subset as exactly those indices, and says it will be checked again", async () => {
        const approve = vi.fn(async () => ({
            applied: true as const,
            changeset: "c1",
            proposal: proposalBody({state: {state: "applied", changeset: "c1"}, approvable: false}),
        }));
        mount(proposalBody(), proposalItem(), {approve});
        await screen.findByTestId("proposal-approve");
        expect(screen.queryByTestId("proposal-recheck-note")).toBeNull();
        await fireEvent.click(screen.getAllByTestId("proposal-edit-choice")[1]);
        expect(screen.getByTestId("proposal-recheck-note").textContent).toBe("The selected edits will be checked again before they're written.");
        expect(screen.getByTestId("proposal-approve").textContent?.trim()).toBe("Approve 2 of 3");
        await fireEvent.click(screen.getByTestId("proposal-approve"));
        await vi.waitFor(() => expect(approve).toHaveBeenCalledWith("s1", "p1", [0, 2]));
    });

    it("won't approve nothing", async () => {
        mount(proposalBody());
        await screen.findByTestId("proposal-approve");
        for (const box of screen.getAllByTestId("proposal-edit-choice")) await fireEvent.click(box);
        expect((screen.getByTestId("proposal-approve") as HTMLButtonElement).disabled).toBe(true);
    });

    it("shows a note as a note, and it doesn't stop approval", async () => {
        const noted = proposalBody({
            checks: [{name: "Accounts left declared but unused", ok: null, detail: "Nothing posts to equity:old.", declared: false, note: true}],
        });
        mount(noted, proposalItem());
        const check = await screen.findByTestId("proposal-check");
        expect(check.textContent).toContain("note");
        expect(check.textContent).toContain("Nothing posts to equity:old.");
        expect(screen.getByTestId("proposal-approve")).toBeTruthy();
    });

    it("has no include warning when the proposal changes no include", async () => {
        mount(proposalBody());
        await screen.findByTestId("proposal-approve");
        expect(screen.queryByTestId("proposal-include-warning")).toBeNull();
        expect(screen.queryByTestId("proposal-include-ack")).toBeNull();
    });

    it("warns loudly about an added or removed include, and approves only once ticked (issue #157)", async () => {
        const approve = vi.fn(async () => ({
            applied: true as const,
            changeset: "c1",
            proposal: proposalBody({state: {state: "applied", changeset: "c1"}, approvable: false}),
        }));
        const body = proposalBody({
            includeChanges: [
                {file: "main.journal", change: "removed", line: "include prices.journal"},
                {file: "main.journal", change: "added", line: "include ../shared/prices.journal"},
            ],
        });
        mount(body, proposalItem(), {approve});
        const button = (await screen.findByTestId("proposal-approve")) as HTMLButtonElement;
        const warning = screen.getByTestId("proposal-include-warning");
        expect(warning.getAttribute("role")).toBe("alert");
        expect(warning.textContent).toContain("This change alters which files your books are read from.");
        const lines = screen.getAllByTestId("proposal-include-change").map((li) => li.textContent?.replace(/\s+/g, " ").trim());
        expect(lines).toEqual([
            "Removes include prices.journal from main.journal: that file will no longer be read.",
            "Adds include ../shared/prices.journal to main.journal: Ledgeline (and hledger) will read that file as part of your books, even if it is outside this folder.",
        ]);
        expect(warning.textContent).toContain("Review it carefully before approving.");

        expect(button.disabled).toBe(true);
        await fireEvent.click(button);
        expect(approve).not.toHaveBeenCalled();

        const ack = screen.getByTestId("proposal-include-ack") as HTMLInputElement;
        expect(ack.checked).toBe(false);
        await fireEvent.click(ack);
        expect(button.disabled).toBe(false);
        await fireEvent.click(button);
        await vi.waitFor(() => expect(approve).toHaveBeenCalledWith("s1", "p1", undefined));
    });

    it("still shows the include warning on a blocked proposal, with nothing to tick", async () => {
        const body = proposalBody({
            approvable: false,
            checks: [{name: "journal parses", ok: false, detail: "x", declared: false, note: false}],
            includeChanges: [{file: "main.journal", change: "added", line: "include ~/x.journal"}],
        });
        mount(body, proposalItem({approvable: false, failed: ["journal parses"]}));
        await screen.findByTestId("proposal-blocked");
        expect(screen.getByTestId("proposal-include-warning")).toBeTruthy();
        expect(screen.queryByTestId("proposal-include-ack")).toBeNull();
    });

    it("has no Approve at all when a check failed (A10), only Send back and Discard", async () => {
        const failing = proposalBody({
            approvable: false,
            checks: [{name: "balance unchanged: expenses", ok: false, detail: "expenses:apple 2026-03: $30.21 → 0", declared: true, note: false}],
        });
        mount(failing, proposalItem({approvable: false, failed: ["balance unchanged: expenses"]}));
        expect((await screen.findByTestId("proposal-blocked")).textContent).toBe("A check failed, so this can't be approved.");
        expect(screen.queryByTestId("proposal-approve")).toBeNull();
        expect(screen.queryByRole("button", {name: /approve/i})).toBeNull();
        expect(screen.getByTestId("proposal-send-back-open")).toBeTruthy();
        expect(screen.getByTestId("proposal-discard")).toBeTruthy();
        expect(card().querySelector("pre")?.textContent).toBe("expenses:apple 2026-03: $30.21 → 0");
    });

    it("has no Approve when the engine's event and body disagree", async () => {
        mount(proposalBody(), proposalItem({approvable: false}));
        await screen.findByTestId("proposal-blocked");
        expect(screen.queryByTestId("proposal-approve")).toBeNull();
    });

    it.each([
        [{state: "applied", changeset: "c1"}, "proposal-applied"],
        [{state: "discarded"}, "proposal-discarded"],
        [{state: "sentBack"}, "proposal-sent-back"],
        [{state: "superseded", by: "p2"}, "proposal-superseded"],
    ] as const)("never offers Approve on a %o proposal, even if it claims approvable", async (state, shown) => {
        mount(proposalBody({state, approvable: true}), proposalItem({state, approvable: true}));
        await screen.findByTestId(shown);
        expect(screen.queryByTestId("proposal-approve")).toBeNull();
        expect(screen.queryByTestId("proposal-send-back-open")).toBeNull();
    });

    it("collapses a superseded card to a link to its replacement", async () => {
        mount(proposalBody(), proposalItem({state: {state: "superseded", by: "p2"}}));
        const line = await screen.findByTestId("proposal-superseded");
        expect(line.textContent?.replace(/\s+/g, " ").trim()).toBe("Replaced by p2.");
        expect(screen.queryByTestId("proposal-diff")).toBeNull();
    });

    it("shows a hostile diff line as text", async () => {
        const hostile = proposalBody({files: [{id: "main.journal", diff: '@@ -0,0 +1 @@\n+<img src=x onerror="alert(1)"><script>alert(2)</script>'}]});
        mount(hostile);
        await screen.findByTestId("proposal-diff");
        expect(card().querySelector("img, script")).toBeNull();
        expect(card().querySelector('[data-kind="add"]')?.textContent).toBe('+<img src=x onerror="alert(1)"><script>alert(2)</script>');
    });

    it("shows the books-changed notice and the re-checked card, writing nothing", async () => {
        const approve = vi.fn(async () => ({
            applied: false as const,
            restaged: true as const,
            message: "The books changed since this was checked. It has been checked again; review it before approving.",
            proposal: proposalBody({rationale: "Re-checked."}),
        }));
        const {booksChanged} = mount(proposalBody(), proposalItem(), {approve});
        await fireEvent.click(await screen.findByTestId("proposal-approve"));
        expect((await screen.findByTestId("proposal-restaged")).textContent).toContain("The books changed since this was checked.");
        expect(card().textContent).toContain("Re-checked.");
        expect(screen.getByTestId("proposal-approve")).toBeTruthy();
        expect(booksChanged).not.toHaveBeenCalled();
    });

    it("shows a refusal in the engine's words", async () => {
        const approve = vi.fn(async () => {
            throw new ConflictError("wait for the assistant to finish answering");
        });
        mount(proposalBody(), proposalItem(), {approve});
        await fireEvent.click(await screen.findByTestId("proposal-approve"));
        expect((await screen.findByTestId("proposal-error")).textContent).toBe("Wait for the assistant to finish answering.");
    });

    it("disables Approve while the assistant is answering", async () => {
        const {chat} = mount(proposalBody());
        chat.busy = true;
        expect(((await screen.findByTestId("proposal-approve")) as HTMLButtonElement).disabled).toBe(true);
    });

    it("sends back with the comment and follows the new turn", async () => {
        const sendBack = vi.fn(async () => 3);
        const {chat} = mount(proposalBody(), proposalItem(), {
            sendBack,
            openSession: async () => ({id: "s1", profile: localProfile(), capabilities: {tools: true, vision: false, contextWindow: null}, promptVersion: 1}),
        });
        chat.session = {id: "s1", profile: localProfile(), capabilities: {tools: true, vision: false, contextWindow: null}, promptVersion: 1};
        await fireEvent.click(await screen.findByTestId("proposal-send-back-open"));
        await fireEvent.input(screen.getByTestId("proposal-comment"), {target: {value: " Use expenses:software for the app "}});
        await fireEvent.click(screen.getByTestId("proposal-send-back-submit"));
        await vi.waitFor(() => expect(sendBack).toHaveBeenCalledWith("s1", "p1", "Use expenses:software for the app"));
        expect(chat.busy).toBe(true);
        chat.newChat();
    });

    it("undoes an applied change, or shows the refusal verbatim", async () => {
        const undo = vi.fn(async () => {
            throw new ConflictError("main.journal changed since this was applied; undo would overwrite newer work");
        });
        const applied = {state: "applied", changeset: "c1"} as const;
        mount(proposalBody({state: applied, approvable: false}), proposalItem({state: applied, approvable: false}), {undo});
        await fireEvent.click(await screen.findByTestId("proposal-undo"));
        expect((await screen.findByTestId("proposal-undo-error")).textContent).toBe(
            "main.journal changed since this was applied; undo would overwrite newer work"
        );
    });

    it("marks the card Undone after an undo", async () => {
        const undo = vi.fn(async () => ({id: "c1", title: "Split", undone: true}));
        const applied = {state: "applied", changeset: "c1"} as const;
        const {booksChanged} = mount(proposalBody({state: applied, approvable: false}), proposalItem({state: applied, approvable: false}), {undo});
        await fireEvent.click(await screen.findByTestId("proposal-undo"));
        await screen.findByTestId("proposal-undone");
        expect(undo).toHaveBeenCalledWith("c1");
        expect(booksChanged).toHaveBeenCalledOnce();
    });
});

describe("COMPONENT ChangesHistory", () => {
    function history(overrides: Partial<AssistantApi> = {}) {
        const api: AssistantApi = {
            ...pendingApi(),
            changesets: vi.fn(async () => ({
                changesets: [
                    {id: "c2", title: "Split the Apple charge", appliedAt: "2026-11-27T10:00:00+00:00", files: ["main.journal", "2026.journal"], undone: false},
                    {id: "c1", title: "Declare accounts", appliedAt: "2026-11-26T09:00:00+00:00", files: ["accounts.journal"], undone: true},
                ],
                keep: 50,
            })),
            ...overrides,
        };
        const chat = new AssistantChat(() => api);
        render(ChangesHistory, {proposals: chat.proposals});
        return api;
    }

    it("lists the books' changesets from the engine, with Undo on those not undone", async () => {
        history();
        const rows = await screen.findAllByTestId("changeset");
        expect(rows).toHaveLength(2);
        expect(rows[0].textContent).toContain("main.journal, 2026.journal");
        expect(within(rows[0]).getByTestId("changeset-undo")).toBeTruthy();
        expect(within(rows[1]).queryByTestId("changeset-undo")).toBeNull();
        expect(within(rows[1]).getByText("Undone")).toBeTruthy();
        expect(screen.getByTestId("changes-history").textContent).toContain("only while they are unchanged since the change");
    });

    it("shows an undo refusal naming the files, as the engine sent it", async () => {
        const refusal = "2026.journal changed since this was applied; undo would overwrite newer work";
        history({
            undo: vi.fn(async () => {
                throw new ConflictError(refusal);
            }),
        });
        const rows = await screen.findAllByTestId("changeset");
        await fireEvent.click(within(rows[0]).getByTestId("changeset-undo"));
        expect((await screen.findByTestId("changeset-undo-error")).textContent).toBe(refusal);
    });
});
