// The chat mounted: disclosure lines for what was sent, the input's
// keys (Enter sends, Shift+Enter doesn't), Stop while busy, and the panel
// closing on Escape.

import {fireEvent, render, screen, within} from "@testing-library/svelte";
import {tick} from "svelte";
import {describe, expect, it, vi} from "vitest";
import type {AssistantApi} from "../api";
import {AssistantChat as Chat} from "../chatStore.svelte";
import {hostedProfile, localProfile} from "../fixtures";
import {ANSWER_SESSION} from "../results/store.svelte";
import {pendingApi} from "../testApi";
import type {ChatItem} from "../transcript";
import type {WireProfile} from "../types";
import AssistantChat from "./AssistantChat.svelte";
import AssistantPanel from "./AssistantPanel.svelte";
import ChatItemView from "./ChatItemView.svelte";

const result: ChatItem = {
    key: "r",
    kind: "toolResult",
    id: "c",
    name: "hledger",
    ok: true,
    summary: "214 rows from hledger register",
    sent: "2026-01-01 Shop  $5",
};

function fakeApi(send = vi.fn(async () => 1)): AssistantApi {
    const never = () => new Promise<never>(() => {});
    return {
        ...pendingApi(),
        status: never,
        config: never,
        putProfile: never,
        deleteProfile: never,
        putKey: never,
        deleteKey: never,
        check: never,
        setDefault: never,
        openSession: async () => ({id: "s1", profile: localProfile(), capabilities: {tools: true, vision: false, contextWindow: null}, promptVersion: 1}),
        send,
        events: never,
        cancel: vi.fn(async () => true),
        dataset: never,
        close: async () => {},
    };
}

describe("COMPONENT ChatItemView", () => {
    it("discloses what went to a local model, collapsed", () => {
        render(ChatItemView, {item: result, profile: localProfile()});
        const line = screen.getByTestId("chat-tool-result") as HTMLDetailsElement;
        expect(line.open).toBe(false);
        expect(line.querySelector("summary")?.textContent?.replace(/\s+/g, " ").trim()).toBe("Sent to Qwen on this Mac: 214 rows from hledger register");
        expect(screen.getByTestId("chat-sent").textContent).toBe("2026-01-01 Shop  $5");
        expect(line.hasAttribute("data-hosted")).toBe(false);
    });

    it("marks what went to a third-party service", () => {
        render(ChatItemView, {item: result, profile: hostedProfile() as WireProfile});
        const line = screen.getByTestId("chat-tool-result");
        expect(line.hasAttribute("data-hosted")).toBe(true);
        expect(within(line).getByText("third party")).toBeTruthy();
        expect(line.textContent).toContain("Sent to Claude: 214 rows");
    });

    it("collapses tool calls and thinking, and shows errors and endings", () => {
        render(ChatItemView, {item: {key: "a", kind: "toolCall", id: "c", name: "search_docs", arguments: '{\n  "q": "x"\n}'}, profile: null});
        expect((screen.getByTestId("chat-tool-call") as HTMLDetailsElement).open).toBe(false);
        render(ChatItemView, {item: {key: "b", kind: "reasoning", text: "hmm"}, profile: null});
        expect((screen.getByTestId("chat-reasoning") as HTMLDetailsElement).open).toBe(false);
        render(ChatItemView, {item: {key: "c", kind: "error", message: "Boom."}, profile: null});
        expect(screen.getByRole("alert").textContent).toBe("Boom.");
        render(ChatItemView, {item: {key: "d", kind: "ended", reason: "cancelled"}, profile: null});
        expect(screen.getByTestId("chat-ended").textContent).toBe("Stopped.");
    });

    it("renders a user message as plain text, markup and all", () => {
        render(ChatItemView, {item: {key: "u", kind: "user", text: "**not bold** <b>x</b>", turn: 1}, profile: null});
        expect(screen.getByTestId("chat-user").textContent).toBe("**not bold** <b>x</b>");
    });
});

describe("COMPONENT AssistantChat", () => {
    it("sends on Enter, not on Shift+Enter, and shows the message", async () => {
        const send = vi.fn(async () => 1);
        const chat = new Chat(() => fakeApi(send));
        render(AssistantChat, {chat, profile: localProfile()});
        const input = screen.getByTestId("chat-input") as HTMLTextAreaElement;
        await fireEvent.input(input, {target: {value: "line one"}});
        await fireEvent.keyDown(input, {key: "Enter", shiftKey: true});
        // The Enter that picks a word in an input method: Safari marks it only with the key code.
        await fireEvent.keyDown(input, {key: "Enter", keyCode: 229});
        expect(send).not.toHaveBeenCalled();
        await fireEvent.keyDown(input, {key: "Enter"});
        await vi.waitFor(() => expect(send).toHaveBeenCalledWith("s1", "line one", []));
        expect(screen.getByTestId("chat-user").textContent).toBe("line one");
        expect(input.value).toBe("");
        // A turn is running: Stop shows, Send is off.
        expect(screen.getByTestId("chat-stop")).toBeTruthy();
        await fireEvent.click(screen.getByTestId("chat-stop"));
        chat.newChat();
    });

    it("shows the profile, where it runs and its tier", () => {
        render(AssistantChat, {chat: new Chat(() => null), profile: hostedProfile()});
        const header = screen.getByTestId("assistant-chat").querySelector("header") as HTMLElement;
        expect(within(header).getByText("Claude")).toBeTruthy();
        expect(within(header).getByText("hosted")).toBeTruthy();
        expect(within(header).getByText("Help")).toBeTruthy();
    });

    it("focuses the input when asked", async () => {
        const chat = new Chat(() => null);
        render(AssistantChat, {chat, profile: localProfile()});
        (document.activeElement as HTMLElement | null)?.blur();
        chat.requestFocus();
        await tick();
        await vi.waitFor(() => expect(document.activeElement).toBe(screen.getByTestId("chat-input")));
    });
});

describe("COMPONENT AssistantChat profile picker", () => {
    const helper = localProfile({id: "helper", name: "Helper", access: "help"});
    const profiles = [helper, localProfile()];

    it("is shown only with more than one profile, on the chat's profile", () => {
        render(AssistantChat, {chat: new Chat(() => null), profile: localProfile(), profiles: [localProfile()]});
        expect(screen.queryByTestId("chat-profile")).toBeNull();
        render(AssistantChat, {chat: new Chat(() => null), profile: localProfile(), profiles});
        const select = screen.getByTestId("chat-profile") as HTMLSelectElement;
        expect(select.value).toBe("local");
        expect([...select.options].map((o) => o.textContent)).toEqual(["Helper (local, Help)", "Qwen on this Mac (local, Propose)"]);
    });

    it("switches an empty chat at once", async () => {
        const chat = new Chat(() => null);
        render(AssistantChat, {chat, profile: localProfile(), profiles});
        await fireEvent.change(screen.getByTestId("chat-profile"), {target: {value: "helper"}});
        expect(chat.profileId).toBe("helper");
        expect(screen.queryByTestId("profile-switch-confirm")).toBeNull();
        expect(within(screen.getByTestId("assistant-chat").querySelector("header") as HTMLElement).getByText("Help")).toBeTruthy();
    });

    it("asks first when the chat has messages: Keep puts the picker back, the confirm button starts over with the input filled", async () => {
        const chat = new Chat(() => null);
        chat.items = [{key: "u", kind: "user", text: "food spending?", turn: 1, attachments: [{name: "bill.pdf", image: false}]}];
        render(AssistantChat, {chat, profile: localProfile(), profiles});
        // The input takes focus a tick after mounting; let that happen first.
        await tick();
        const select = screen.getByTestId("chat-profile") as HTMLSelectElement;

        await fireEvent.change(select, {target: {value: "helper"}});
        const dialog = screen.getByTestId("profile-switch-confirm");
        expect(dialog.textContent).toContain("Start a new chat on Helper?");
        expect(screen.getByTestId("profile-switch-attachments")).toBeTruthy();
        await vi.waitFor(() => expect(document.activeElement).toBe(screen.getByTestId("profile-switch-ok")));
        await fireEvent.click(within(dialog).getByText("Keep this chat"));
        expect(screen.queryByTestId("profile-switch-confirm")).toBeNull();
        expect(select.value).toBe("local");
        expect(chat.items).toHaveLength(1);
        expect(chat.profileId).toBeNull();

        await fireEvent.change(select, {target: {value: "helper"}});
        await fireEvent.click(screen.getByTestId("profile-switch-ok"));
        expect(chat.items).toEqual([]);
        expect(chat.profileId).toBe("helper");
        expect((screen.getByTestId("chat-input") as HTMLTextAreaElement).value).toBe("food spending?");
        await tick();
        // Back in the input, so one Enter sends it.
        await vi.waitFor(() => expect(document.activeElement).toBe(screen.getByTestId("chat-input")));
        expect((screen.getByTestId("chat-profile") as HTMLSelectElement).value).toBe("helper");
    });

    it("New chat is the primary button", () => {
        render(AssistantChat, {chat: new Chat(() => null), profile: localProfile()});
        expect(screen.getByText("New chat").classList.contains("btn-primary")).toBe(true);
    });
});

describe("COMPONENT AssistantChat results", () => {
    it("Show on a dataset line opens it as a table and, from the panel, goes to the full view", async () => {
        const chat = new Chat(() => null);
        chat.items = [{key: "s1-4", kind: "dataset", sessionId: "s1", datasetId: "d3", title: "Spending", rows: 214}];
        const openResults = vi.fn();
        render(AssistantChat, {chat, profile: localProfile(), onOpenResults: openResults});
        expect(screen.getByTestId("chat-dataset").textContent).toContain("Dataset d3: Spending (214 rows)");
        await fireEvent.click(screen.getByTestId("chat-dataset-show"));
        expect(chat.results.views).toEqual([{key: "table-s1-d3", sessionId: "s1", datasetId: "d3", title: "Spending", spec: {kind: "table"}}]);
        expect(openResults).toHaveBeenCalledOnce();
        const link = screen.getByTestId("chat-results-link");
        expect(link.textContent?.trim()).toBe("1 result — open full view");
        await fireEvent.click(within(link).getByRole("button"));
        expect(openResults).toHaveBeenCalledTimes(2);
    });

    it("on the full view, Show also asks for the results (a phone switches to its Results tab)", async () => {
        const chat = new Chat(() => null);
        chat.items = [{key: "s1-4", kind: "dataset", sessionId: "s1", datasetId: "d3", title: "Spending", rows: 214}];
        const shown = vi.fn();
        render(AssistantChat, {chat, profile: localProfile(), onShowResult: shown});
        await fireEvent.click(screen.getByTestId("chat-dataset-show"));
        expect(chat.results.views).toHaveLength(1);
        expect(shown).toHaveBeenCalledOnce();
        expect(screen.queryByTestId("chat-results-link")).toBeNull();
    });

    it("opens a table typed in an answer as a result to chart, never to save as a report", async () => {
        const chat = new Chat(() => null);
        chat.items = [{key: "a1", kind: "assistant", text: "| Month | Spent |\n|---|---:|\n| 2025-01 | $10 |\n| 2025-02 | $12.50 |"}];
        const shown = vi.fn();
        render(AssistantChat, {chat, profile: localProfile(), onShowResult: shown});
        await fireEvent.click(screen.getByTestId("md-table-open"));
        expect(shown).toHaveBeenCalledOnce();
        const [view] = chat.results.views;
        expect(view).toMatchObject({sessionId: ANSWER_SESSION, title: "From the answer: Month, Spent", spec: {kind: "table"}});
        const state = chat.results.stateOf(view);
        expect(state?.status === "ready" && state.data.columns).toEqual([
            {name: "Month", kind: "date"},
            {name: "Spent", kind: "amount"},
        ]);
    });

    it("has no results link on the full view, where the pane is beside it", () => {
        const chat = new Chat(() => null);
        chat.results.openTable("s1", "d3", "Spending");
        render(AssistantChat, {chat, profile: localProfile()});
        expect(screen.queryByTestId("chat-results-link")).toBeNull();
    });

    it("Open on a view line reopens its tab", async () => {
        const chat = new Chat(() => null);
        chat.items = [{key: "s1-6", kind: "view", sessionId: "s1", datasetId: "d3", title: "By month", spec: {kind: "line", x: "month", y: ["total"]}}];
        render(AssistantChat, {chat, profile: localProfile()});
        expect(screen.getByTestId("chat-view").textContent).toContain("Showing By month as a line chart.");
        await fireEvent.click(screen.getByTestId("chat-view-open"));
        expect(chat.results.current?.key).toBe("s1-6");
    });
});

describe("COMPONENT AssistantPanel", () => {
    it("closes on Escape, from the input too", async () => {
        const chat = new Chat(() => null);
        chat.openPanel();
        render(AssistantPanel, {chat, profile: localProfile(), onOpenFullView: () => {}});
        const input = screen.getByTestId("chat-input");
        input.focus();
        await fireEvent.keyDown(input, {key: "Escape"});
        expect(chat.panelOpen).toBe(false);
    });
});
