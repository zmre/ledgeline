// The drawer's two kinds of row.
//
// Every finding used to be anchored to a transaction, so every row in this
// drawer was a button that scrolled the journal table to it. `account-tag` is
// the first finding anchored to an `account` DIRECTIVE instead, and there is no
// row to scroll to — so the rendering has to branch, and the branch has to be
// visible from the outside:
//
//   anchored   -> a <button>, showing the transaction's date and description
//   unanchored -> plain text, showing the ACCOUNT NAME, with no click target
//                 (or, for a finding about a FILE LINE, just its message,
//                 which starts `file:line:`)
//
// The second half is the part worth a test. "Not clickable" is easy to get
// wrong in a way nothing else notices: a button that calls a handler which
// early-returns still LOOKS clickable, still takes focus, still invites the
// click, and does nothing when it lands. Asserting on the element rather than on
// the handler is what keeps that honest.

import {render, screen} from "@testing-library/svelte";
import {describe, expect, it, vi} from "vitest";
import type {Problem} from "#lib/checks/engine.js";

const requestFocus = vi.fn();

// The drawer reads two stores and SvelteKit's navigation. Only `problems`
// carries anything this file asserts on — every finding brings its own date and
// description now, so the journal is not consulted at all — and
// the rest are stubbed to keep the component mountable.
//
// `drawerOpen` is part of that state now, because the drawer only renders its
// contents when it is OPEN — a closed drawer is hidden by daisyUI with
// `visibility: hidden` rather than `display: none`, so building 21k findings
// into it was real layout work for a panel nobody had asked for. Every
// assertion about a ROW therefore has to open it first; `show()` does that, and
// the last test pins the empty-when-closed half.
const state = {problems: [] as Problem[], drawerOpen: true};

vi.mock("$app/navigation", () => ({goto: vi.fn()}));
vi.mock("$app/paths", () => ({resolve: (path: string) => path}));
vi.mock("$app/state", () => ({page: {url: new URL("http://localhost/")}}));
vi.mock("#lib/stores/filters.svelte.js", () => ({
    filters: {value: {from: null, to: null}, setRange: vi.fn()},
}));
vi.mock("#lib/stores/problems.svelte.js", () => ({
    problems: {
        get all() {
            return state.problems;
        },
        get count() {
            return state.problems.length;
        },
        get drawerOpen() {
            return state.drawerOpen;
        },
        set drawerOpen(open: boolean) {
            state.drawerOpen = open;
        },
        hidden: {count: 0, byTag: 0, byDate: 0, through: null, closedThrough: null},
        showHidden: false,
        listError: null,
        generation: "g1",
        requestFocus,
    },
}));

const {default: ProblemsDrawer} = await import("./ProblemsDrawer.svelte");

// The engine's real sentence, both halves (see `journal_to_tag_diagnostics` in
// wire.rs): the accepted codes, then what ignoring the tag COST. The second
// clause is why this is a usable warning rather than a shrug, and it is per-tag
// — `valuation:` names a number that will read zero — so a fixture that stops at
// the semicolon is testing a message the engine does not send.
const unanchored: Problem = {
    txnIndex: null,
    account: "assets:property:house",
    rule: "account-tag",
    severity: "warning",
    message:
        "account 'assets:property:house' declares `holdings: real-estate`, which is not one of stocks, other, none; " +
        "the tag is ignored and the account is classified mechanically (does it hold a non-currency commodity?)",
};

// A finding about a FILE LINE: neither a transaction nor an account, its
// location leading the message, as `journal_to_parse_diagnostics` words it.
const fileLine: Problem = {
    txnIndex: null,
    rule: "strict-syntax",
    severity: "error",
    message: "books.journal:12: hledger 2 refuses `end apply account` with no block open",
};

const anchored: Problem = {
    txnIndex: 7,
    date: "2026-03-04",
    description: "Rent",
    rule: "unbalanced",
    severity: "error",
    message: "This transaction is unbalanced.",
};

/** Render the drawer OPEN — the only state in which it has rows to assert on. */
function show(problems: Problem[]): void {
    state.problems = problems;
    state.drawerOpen = true;
    render(ProblemsDrawer);
}

describe("COMPONENT ProblemsDrawer — unanchored findings", () => {
    it("renders an account-anchored finding with the ACCOUNT NAME and no click target", () => {
        show([unanchored]);

        // The account name takes the slot a transaction's date would occupy, so
        // the row still answers "what is this about?".
        expect(screen.getByText("assets:property:house")).toBeTruthy();
        expect(screen.getByText(unanchored.message)).toBeTruthy();

        // ...and there is nothing to click. Not a disabled button, not a button
        // with a no-op handler — no button at all.
        expect(screen.queryByRole("button")).toBeNull();
    });

    it("still renders an anchored finding as a button that can jump", () => {
        show([anchored]);

        const button = screen.getByRole("button");
        expect(button.textContent).toContain("2026-03-04");
        expect(button.textContent).toContain("Rent");
    });

    it("renders both kinds together, with exactly one button between them", () => {
        show([anchored, unanchored]);

        expect(screen.getAllByRole("button")).toHaveLength(1);
        expect(screen.getByText("assets:property:house")).toBeTruthy();
        // Two rules, so two groups, and the badge counts both findings.
        expect(screen.getByText("2 findings")).toBeTruthy();
    });

    it("shows '(no description)' for an anchored finding without one", () => {
        show([{...anchored, description: ""}]);
        expect(screen.getByRole("button").textContent).toContain("(no description)");
    });

    it("gives the rule a human label rather than showing the wire id", () => {
        show([unanchored]);
        expect(screen.getByText("Unknown account tag value")).toBeTruthy();
        expect(screen.queryByText("account-tag")).toBeNull();
    });

    it("labels an unreadable currency tag on a commodity directive", () => {
        show([
            {...fileLine, rule: "commodity-tag", severity: "warning", message: "main.journal:3: `currency: cad` is not a currency code; the tag is ignored"},
        ]);
        expect(screen.getByText("Unknown commodity tag value")).toBeTruthy();
        expect(screen.queryByText("commodity-tag")).toBeNull();
    });

    it("counts an unanchored finding in the badge, so it cannot be silently ignored", () => {
        show([unanchored]);
        expect(screen.getByText("1 finding")).toBeTruthy();
    });

    it("renders a finding about a file line with its label and message, and nothing to click", () => {
        show([anchored, fileLine]);

        expect(screen.getByText("Syntax hledger 2 refuses")).toBeTruthy();
        expect(screen.getByText(fileLine.message)).toBeTruthy();
        // The only button is the anchored finding's jump; the file finding has no
        // account slot either, so no "—" placeholder standing in for one.
        expect(screen.getAllByRole("button")).toHaveLength(1);
        expect(screen.getByRole("button").textContent).not.toContain(fileLine.message);
        expect(screen.queryByText("—")).toBeNull();
        expect(screen.getByText("2 findings")).toBeTruthy();
    });

    it("badges a group with its worst severity, not its first", () => {
        const unchecked: Problem = {txnIndex: null, rule: "assert-rule", severity: "warning", message: "books.journal:30: can't check `any:` terms"};
        const failed: Problem = {txnIndex: null, rule: "assert-rule", severity: "error", message: "books.journal:31: This assert directive failed"};
        show([unchecked, failed]);
        expect(screen.getByText("Assert directive")).toBeTruthy();
        expect(screen.getByTestId("problem-group-count").className).toContain("badge-error");
    });

    it("keeps a file finding and an account named `null` with the same message apart", () => {
        // Same rule and message, so the same `{#each}` block: one key between
        // them would throw, and take the whole drawer down.
        show([fileLine, {...fileLine, account: "null"}]);
        expect(screen.getAllByText(fileLine.message)).toHaveLength(2);
        expect(screen.getByText("null")).toBeTruthy();
    });
});

// The drawer is mounted globally by `+layout.svelte`, on every page, and daisyUI
// hides a closed one with `visibility: hidden` — the subtree is still built and
// laid out. So "closed" has to mean "empty", not "invisible": a journal with
// 21,429 findings was otherwise paying ~215,000 DOM nodes on the Reports tab.
//
// jsdom has no layout engine and cannot assert on visibility, which is exactly
// why this asserts on the ABSENCE of the rows instead — the property that
// actually saves the work.
describe("COMPONENT ProblemsDrawer — closed", () => {
    it("renders no findings at all while the drawer is closed", () => {
        state.problems = [anchored, unanchored];
        state.drawerOpen = false;
        render(ProblemsDrawer);

        expect(screen.queryByText("2 findings")).toBeNull();
        expect(screen.queryByRole("button")).toBeNull();
        expect(screen.queryByText("assets:property:house")).toBeNull();
        expect(screen.queryByText(anchored.message)).toBeNull();
    });

    it("still mounts the aside daisyUI slides in, so the open transition survives", () => {
        state.problems = [anchored];
        state.drawerOpen = false;
        const {container} = render(ProblemsDrawer);

        // The panel element itself is unconditional; only its CONTENTS are guarded.
        expect(container.querySelector("aside")).not.toBeNull();
        expect(container.querySelector(".drawer-overlay")).not.toBeNull();
    });
});
