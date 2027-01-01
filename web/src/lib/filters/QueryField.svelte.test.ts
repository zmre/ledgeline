// The field's keyboard, which is the whole feature for somebody who never
// touches a mouse, and the promise that typing never waits: a late suggestion
// is dropped, and a failed one says nothing.

import {fireEvent, render, screen, waitFor} from "@testing-library/svelte";
import {afterEach, beforeEach, describe, expect, it, vi} from "vitest";
import {connectFakeEngine} from "#lib/testing/fakeEngine.js";
import {keymap} from "#ui/keys/keymap.svelte.js";
import QueryField from "./QueryField.svelte";
import type {FilterPlace} from "./types";

const json = (body: unknown): Response => new Response(JSON.stringify(body), {status: 200, headers: {"Content-Type": "application/json"}});

const SUGGESTIONS = {
    suggestions: [
        {kind: "accounts", label: "named “corner”", count: 3, before: "acct:corner ", after: ""},
        {
            kind: "payee",
            label: "Corner Market",
            count: 87,
            before: "payee:'corner m' ",
            after: "",
            spellings: [
                {kind: "payee", label: "CORNER MKT #12", count: 80, before: "payee:'corner mkt #12' ", after: ""},
                {kind: "payee", label: "Corner Market", count: 7, before: "payee:'corner market' ", after: ""},
            ],
        },
    ],
};
const EXAMPLES = {
    examples: [
        {text: "payee:acme", means: "One payee"},
        {text: "not:payee:acme", means: "Everything else"},
    ],
};

let asked: URL[] = [];
let answer: (url: URL) => Promise<Response> | Response;

beforeEach(async () => {
    await connectFakeEngine();
    asked = [];
    answer = (url) => json(url.pathname.endsWith("/examples") ? EXAMPLES : SUGGESTIONS);
    vi.stubGlobal("fetch", (url: string) => {
        const parsed = new URL(url);
        asked.push(parsed);
        return Promise.resolve(answer(parsed));
    });
});
afterEach(() => {
    keymap.reset();
    vi.unstubAllGlobals();
});

function setup(value = "", place: FilterPlace = "reports") {
    const applied: string[] = [];
    const view = render(QueryField, {
        value,
        place,
        label: "Filter",
        placeholder: "Filter",
        clearLabel: "Clear filter",
        keyId: "test-filter",
        onInput: (text: string) => void view.rerender({value: text}),
        onApply: (text: string) => applied.push(text),
    });
    const field = (): HTMLInputElement => screen.getByRole("combobox", {name: "Filter"});
    return {
        applied,
        field,
        /** Letter by letter, as a person does. */
        type: async (text: string): Promise<void> => {
            field().focus();
            for (const letter of text) await fireEvent.input(field(), {target: {value: field().value + letter}});
        },
        /** Press keys in turn; false when the last was left to the browser. */
        press: async (...keys: string[]): Promise<boolean> => {
            let left = true;
            for (const key of keys) left = await fireEvent.keyDown(field(), {key});
            return !left;
        },
    };
}

const options = (): string[] => screen.queryAllByRole("option").map((option) => option.textContent?.replace(/\s+/g, " ").trim() ?? "");
const selected = (): string | undefined =>
    screen
        .queryAllByRole("option")
        .find((option) => option.getAttribute("aria-selected") === "true")
        ?.textContent?.replace(/\s+/g, " ")
        .trim();

describe("COMPONENT QueryField", () => {
    it("asks about the word at the cursor, saying which field it is for", async () => {
        const {type} = setup();
        await type("corner");
        await waitFor(() => expect(options()).toHaveLength(2));
        const last = asked[asked.length - 1];
        expect(last.pathname).toBe("/api/filter/suggest");
        expect(Object.fromEntries(last.searchParams)).toEqual({in: "reports", before: "corner"});
        // A burst of keys is one question.
        expect(asked.length).toBeLessThan("corner".length);
    });

    it("uses what was typed on Enter while nothing is highlighted", async () => {
        const {applied, type, press} = setup();
        await type("corner");
        await waitFor(() => expect(options()).toHaveLength(2));
        expect(selected()).toBeUndefined();
        await press("Enter");
        expect(applied).toEqual(["corner"]);
        expect(options()).toHaveLength(0);
    });

    it.each(["Enter", "Tab"])("puts the highlighted suggestion in on %s, the cursor after it", async (key) => {
        const {applied, field, type, press} = setup();
        await type("corner");
        await waitFor(() => expect(options()).toHaveLength(2));
        await press("ArrowDown", "ArrowDown");
        expect(selected()).toContain("Corner Market");
        await press(key);
        await waitFor(() => expect(field().value).toBe("payee:'corner m' "));
        expect(applied).toEqual(["payee:'corner m' "]);
        expect(document.activeElement).toBe(field());
        expect(field().selectionStart).toBe("payee:'corner m' ".length);
    });

    it.each(["Enter", "Tab"])("forgets the picked row once more is typed, so %s uses the text", async (key) => {
        const {applied, field, type, press} = setup();
        await type("corner");
        await waitFor(() => expect(options()).toHaveLength(2));
        await press("ArrowDown");
        await type(" market");
        // The list for the older text is still up, with nothing in it picked.
        expect(options()).toHaveLength(2);
        expect(selected()).toBeUndefined();
        const taken = await press(key);
        expect(taken).toBe(key === "Enter");
        expect(field().value).toBe("corner market");
        expect(applied).toEqual(key === "Enter" ? ["corner market"] : []);
    });

    it("goes round through what was typed", async () => {
        const {type, press} = setup();
        await type("corner");
        await waitFor(() => expect(options()).toHaveLength(2));
        await press("ArrowUp");
        expect(selected()).toContain("Corner Market");
        await press("ArrowDown");
        expect(selected()).toBeUndefined();
    });

    it("opens a payee's spellings with →, to pick just one, and closes them with ←", async () => {
        const {applied, type, press} = setup();
        await type("corner");
        await waitFor(() => expect(options()).toHaveLength(2));
        await press("ArrowDown", "ArrowDown", "ArrowRight");
        expect(options()).toHaveLength(4);
        await press("ArrowDown");
        expect(selected()).toContain("CORNER MKT #12");
        await press("ArrowLeft");
        expect(options()).toHaveLength(2);
        expect(selected()).toContain("Corner Market");
        await press("ArrowRight", "ArrowDown", "Enter");
        expect(applied).toEqual(["payee:'corner mkt #12' "]);
    });

    it("leaves → to the cursor when nothing is highlighted", async () => {
        const {type, press} = setup();
        await type("corner");
        await waitFor(() => expect(options()).toHaveLength(2));
        expect(await press("ArrowRight")).toBe(false);
        expect(options()).toHaveLength(2);
    });

    it("leaves the field on Escape, and keeps the text", async () => {
        const {field, type, press} = setup();
        await type("corner");
        await waitFor(() => expect(options()).toHaveLength(2));
        await press("Escape");
        expect(document.activeElement).not.toBe(field());
        expect(options()).toHaveLength(0);
        expect(field().value).toBe("corner");
    });

    it("gives up a picked row on Escape before leaving", async () => {
        const {field, type, press} = setup();
        await type("corner");
        await waitFor(() => expect(options()).toHaveLength(2));
        await press("ArrowDown", "Escape");
        expect(options()).toHaveLength(0);
        expect(document.activeElement).toBe(field());
        await press("Escape");
        expect(document.activeElement).not.toBe(field());
        expect(field().value).toBe("corner");
    });

    it("shows examples for `?` in an empty field, and types it anywhere else", async () => {
        const {applied, field, press} = setup();
        await press("?");
        await waitFor(() => expect(options()).toEqual(["payee:acme One payee", "not:payee:acme Everything else"]));
        expect(field().value).toBe("");
        await press("ArrowDown", "Enter");
        await waitFor(() => expect(field().value).toBe("payee:acme "));
        expect(applied).toEqual(["payee:acme "]);
        expect(await press("?")).toBe(false);
    });

    it("opens and closes the examples with the button, and puts in the one clicked", async () => {
        const {field} = setup();
        const help = screen.getByRole("button", {name: "What can I type here?"});
        await fireEvent.click(help);
        await waitFor(() => expect(options()).toHaveLength(2));
        await fireEvent.click(help);
        expect(options()).toHaveLength(0);
        await fireEvent.click(help);
        await waitFor(() => expect(options()).toHaveLength(2));
        await fireEvent.click(screen.getByText("Everything else"));
        await waitFor(() => expect(field().value).toBe("not:payee:acme "));
    });

    it.each([
        ["journal", "Type any text, or use one of these."],
        ["reports", "Type part of an account, or use one of these."],
        ["holdings", "Type part of an account or a stock, or use one of these."],
    ] as const)("says what a plain word finds on %s", async (place, help) => {
        const {press} = setup("", place);
        await press("?");
        await waitFor(() => expect(screen.getByTestId("query-list").textContent).toContain(help));
    });

    it("clears with the ✕, keeping the field", async () => {
        const {applied, field} = setup("corner");
        await fireEvent.click(screen.getByRole("button", {name: "Clear filter"}));
        expect(field().value).toBe("");
        expect(applied[applied.length - 1]).toBe("");
        expect(document.activeElement).toBe(field());
    });

    it("selects the text on `/`, so typing or Delete replaces it", async () => {
        const {field} = setup("corner");
        keymap.handle(new KeyboardEvent("keydown", {key: "/", cancelable: true}));
        expect(document.activeElement).toBe(field());
        expect([field().selectionStart, field().selectionEnd]).toEqual([0, "corner".length]);
    });

    it("drops an answer about text that has moved on", async () => {
        let release: (response: Response) => void = () => undefined;
        answer = () => new Promise<Response>((resolve) => (release = resolve));
        const {field, type} = setup();
        await type("corner");
        await waitFor(() => expect(asked.length).toBeGreaterThan(0));
        await fireEvent.input(field(), {target: {value: ""}});
        release(json(SUGGESTIONS));
        await new Promise((resolve) => setTimeout(resolve, 20));
        expect(options()).toHaveLength(0);
    });

    it("says nothing when suggestions can't be had", async () => {
        answer = () => new Response("", {status: 500});
        const {field, type} = setup();
        await type("corner");
        await waitFor(() => expect(asked.length).toBeGreaterThan(0));
        expect(options()).toHaveLength(0);
        expect(field().value).toBe("corner");
    });
});
